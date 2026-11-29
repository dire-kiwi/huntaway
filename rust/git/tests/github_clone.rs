//! github/GithubRepos.test.ts' cloning and creating cases (the old integrations/github.test.ts and api/projects.test.ts'
//! GitHub cases), over the fake gh (src/bin/fake-gh.rs), whose repositories are cloned from folders here.

mod common;
#[path = "common/fake_gh.rs"]
mod fake_gh;

use std::path::PathBuf;
use std::sync::Arc;

use common::{TestBoard, exists, git, read, write};
use fake_gh::{FakeGitHub, gh_at};
use huntaway_board::{Areas, Fail};
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::repos::GithubRepos;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::github_repos::{CloneProject, NewGithubProject};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::project;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Board {
    b: TestBoard,
    fake: FakeGitHub,
    repos: Arc<GithubRepos>,
    _root: TempDir,
}

/// A board whose gh is the fake GitHub of `state` (`me` its account).
fn board(state: Value) -> Board {
    let mut s = json!({ "accounts": [{ "host": "github.com", "login": "me", "token": "tok-me", "active": true }] });
    if let Value::Object(m) = state {
        for (k, v) in m {
            s[k] = v;
        }
    }
    let fake = FakeGitHub::new(s);
    board_on(&fake.bin.clone(), fake)
}

fn board_on(bin: &str, fake: FakeGitHub) -> Board {
    let root = tempfile::tempdir().unwrap();
    let (gh, git) = gh_at(bin, root.path());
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
    let repos = Arc::new(GithubRepos::with_projects(gh, git, areas, &b.data));
    Board {
        b,
        fake,
        repos,
        _root: root,
    }
}

/// What a failure says: a `Conflict`'s detail, an `Invalid`'s or `External`'s reason.
fn said<T: std::fmt::Debug>(r: Result<T, Fail>) -> String {
    match r {
        Err(Fail::Error(RpcError::Conflict { detail, .. })) => detail,
        Err(Fail::Error(RpcError::Invalid { reason, .. })) => reason,
        Err(Fail::Error(RpcError::External { reason, .. })) => reason,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn tag<T: std::fmt::Debug>(r: &Result<T, Fail>) -> &'static str {
    match r {
        Err(Fail::Error(e)) => e.tag(),
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn mkdir(p: &str) {
    std::fs::create_dir_all(p).unwrap();
}

fn entries(p: &str) -> Vec<String> {
    std::fs::read_dir(p)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Folders with a commit each (a README saying its name) for the fake's repositories to be cloned from.
fn sources(b: &TestBoard, names: &[&str]) -> std::collections::HashMap<String, String> {
    let dir = b.temp_dir();
    names
        .iter()
        .map(|name| {
            let work = format!("{dir}/{name}");
            mkdir(&work);
            write(&format!("{work}/README"), name);
            git(&work, &["init", "-q", "-b", "main"]);
            git(&work, &["add", "-A"]);
            git(&work, &["commit", "-qm", "init"]);
            ((*name).to_owned(), work)
        })
        .collect()
}

/// A repository at `dir` with one commit.
fn repo_at(dir: &str) {
    mkdir(dir);
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

// a_clone_that_fails_is_taken_away_but_gh_failing_after_a_whole_one_keeps_it
#[tokio::test]
async fn takes_a_failed_clone_away_but_keeps_one_gh_failed_after_it_was_whole() {
    let scratch = TestBoard::new();
    let src = sources(&scratch, &["r", "checkout-fails", "upstream-fails"]);
    let x = board(json!({ "repos": {
        "o/r": { "source": src["r"] },
        "o/checkout-fails": { "source": src["checkout-fails"], "cloneBreaks": "checkout" },
        "o/upstream-fails": { "source": src["upstream-fails"], "cloneBreaks": "after" },
        "o/missing": { "cloneFails": "GraphQL: Could not resolve to a Repository with the name 'o/missing'. (repository)" },
    }}));
    let dir = x.b.temp_dir();
    let dest = |name: &str| format!("{dir}/clones/{name}");
    assert!(x.repos.clone_repo(None, "o/r", &dest("r")).await.unwrap());
    assert_eq!(read(&format!("{}/README", dest("r"))), "r");
    assert_eq!(
        git(&dest("r"), &["remote", "get-url", "origin"]),
        "https://github.com/o/r.git"
    );
    // A clone that's there already is taken as it is, without cloning.
    let before = x.fake.calls().len();
    assert!(!x.repos.clone_repo(None, "o/r", &dest("r")).await.unwrap());
    assert_eq!(x.fake.calls().len(), before);

    // Git keeps a clone whose checkout failed, which isn't whole: it goes, from a new folder or an empty one.
    assert!(
        said(
            x.repos
                .clone_repo(None, "o/checkout-fails", &dest("checkout"))
                .await
        )
        .contains("checkout failed")
    );
    assert!(!exists(&dest("checkout")));
    mkdir(&dest("empty"));
    assert!(
        x.repos
            .clone_repo(None, "o/checkout-fails", &dest("empty"))
            .await
            .is_err()
    );
    assert!(
        entries(&dest("empty")).is_empty(),
        "the empty folder stays, empty"
    );

    // gh failing once the clone is whole (a fork's parent it couldn't fetch) leaves it.
    assert!(
        x.repos
            .clone_repo(None, "o/upstream-fails", &dest("upstream"))
            .await
            .unwrap()
    );
    assert_eq!(
        read(&format!("{}/README", dest("upstream"))),
        "upstream-fails"
    );
    // And nothing's taken away when gh can't clone it at all; a folder with something in it is refused first.
    assert!(
        said(
            x.repos
                .clone_repo(None, "o/missing", &dest("missing"))
                .await
        )
        .contains("Could not resolve")
    );
    mkdir(&dest("full"));
    write(&format!("{}/notes.txt", dest("full")), "mine");
    assert!(said(x.repos.clone_repo(None, "o/r", &dest("full")).await).contains("already exists"));
}

// finds_clones_of_a_repository_by_their_remotes, through `clone`'s check of what's there
#[tokio::test]
async fn finds_a_clone_of_a_repository_by_its_remotes_at_the_top_of_the_folder() {
    let x = board(json!({ "repos": {
        "o/r": { "cloneFails": "no" }, "parent/r": { "cloneFails": "no" }, "o/other": { "cloneFails": "not cloned" },
    }}));
    let r = format!("{}/r", x.b.temp_dir());
    repo_at(&r);
    mkdir(&format!("{r}/sub"));
    write(&format!("{r}/sub/f"), "x");
    git(
        &r,
        &["remote", "add", "upstream", "git@github.com:parent/r.git"],
    );
    git(
        &r,
        &["remote", "add", "origin", "https://github.com/O/R.git"],
    );
    assert!(!x.repos.clone_repo(None, "o/r", &r).await.unwrap());
    assert!(!x.repos.clone_repo(None, "parent/r", &r).await.unwrap());
    assert!(said(x.repos.clone_repo(None, "o/other", &r).await).contains("already exists"));
    assert!(
        said(
            x.repos
                .clone_repo(Some("ghe.example.com/me"), "o/r", &r)
                .await
        )
        .contains("already exists"),
        "on another host"
    );
    assert!(
        said(x.repos.clone_repo(None, "o/r", &format!("{r}/sub")).await).contains("already exists"),
        "a folder inside it"
    );
}

// creates_a_repository_for_a_folder
#[tokio::test]
async fn creates_a_repository_for_a_folder_and_leaves_the_folder_as_it_was_when_it_cant() {
    let x = board(json!({}));
    let dir = x.b.temp_dir();
    let created = |key: &str| x.fake.state()["repos"][key].clone();
    let create_calls = || -> Vec<String> {
        x.fake
            .calls()
            .into_iter()
            .map(|(a, _)| a)
            .filter(|a| a.starts_with("repo create"))
            .collect()
    };

    // A folder that isn't there: made a git repository, the repository private, no push (nothing to push).
    let fresh = format!("{dir}/projects/new");
    let made = x
        .repos
        .create_repo(None, &fresh, Some("o"), "new", true)
        .await
        .unwrap();
    assert_eq!(
        (made.full_name.as_str(), made.pushed, made.push_error),
        ("o/new", false, None)
    );
    assert!(exists(&format!("{fresh}/.git")));
    let first = create_calls()[0].clone();
    assert!(
        first.contains("repo create o/new --private --source"),
        "{first}"
    );
    assert!(!first.contains("--push"));
    assert_eq!(
        git(&fresh, &["remote", "get-url", "origin"]),
        "https://github.com/o/new.git"
    );
    assert_eq!(created("o/new")["private"], true);

    // A repository with commits is pushed, and a public one says so. Without an owner, gh's account owns it.
    let old = format!("{dir}/old");
    repo_at(&old);
    let made = x
        .repos
        .create_repo(None, &old, None, "old", false)
        .await
        .unwrap();
    assert_eq!(
        (made.full_name.as_str(), made.pushed, made.push_error),
        ("me/old", true, None)
    );
    assert!(create_calls()[1].contains("repo create old --public --source"));
    assert!(create_calls()[1].contains("--push"));
    assert_eq!(created("me/old")["pushed"], true);

    // A push that fails leaves the repository and the remote, and says so.
    x.fake
        .update(|s| s["pushFails"] = json!("remote: Permission denied"));
    let pf = format!("{dir}/pf");
    repo_at(&pf);
    let made = x
        .repos
        .create_repo(None, &pf, Some("o"), "push-fails", true)
        .await
        .unwrap();
    assert!(!made.pushed);
    assert!(made.push_error.unwrap().contains("Permission denied"));
    assert_eq!(made.full_name, "o/push-fails");
    x.fake.update(|s| {
        s.as_object_mut().unwrap().remove("pushFails");
    });

    // A repository gh can't create leaves the folder as it was: a new folder is taken away, and a folder that wasn't
    // a repository isn't one.
    x.fake.update(|s| {
        s["createFails"] = json!("GraphQL: Name already exists on this account (createRepository)")
    });
    let gone = format!("{dir}/gone/fails");
    assert!(
        said(
            x.repos
                .create_repo(None, &gone, Some("o"), "fails", true)
                .await
        )
        .contains("Name already exists")
    );
    assert!(!exists(&format!("{dir}/gone")));
    let plain = format!("{dir}/plain");
    mkdir(&plain);
    write(&format!("{plain}/f"), "x");
    assert!(
        x.repos
            .create_repo(None, &plain, Some("o"), "fails", true)
            .await
            .is_err()
    );
    assert!(!exists(&format!("{plain}/.git")));
    assert!(exists(&format!("{plain}/f")));

    // A failure takes away only what this call made. A path through a folder that isn't there and back out
    // (`missing/../valuable`) names the folder that is, with what's in it.
    let valuable = format!("{dir}/valuable");
    mkdir(&valuable);
    write(&format!("{valuable}/mine.txt"), "keep");
    assert!(
        said(
            x.repos
                .create_repo(
                    None,
                    &format!("{dir}/missing/../valuable"),
                    Some("o"),
                    "fails",
                    true
                )
                .await
        )
        .contains("Name already exists")
    );
    assert_eq!(read(&format!("{valuable}/mine.txt")), "keep");
    assert!(!exists(&format!("{valuable}/.git")));
    assert!(!exists(&format!("{dir}/missing")));
    // Nor are the folders above a new one that were there.
    assert!(
        said(
            x.repos
                .create_repo(None, &format!("{valuable}/a/b"), Some("o"), "fails", true)
                .await
        )
        .contains("Name already exists")
    );
    assert!(!exists(&format!("{valuable}/a")));
    assert!(exists(&format!("{valuable}/mine.txt")));

    // Git metadata git won't open (a repository without its HEAD) is neither initialised over nor taken away,
    // whether or not gh would have created the repository.
    let broken = format!("{dir}/broken");
    repo_at(&broken);
    std::fs::rename(
        format!("{broken}/.git/HEAD"),
        format!("{broken}/.git/HEAD.saved"),
    )
    .unwrap();
    let calls = create_calls().len();
    for fails in [true, false] {
        x.fake.update(|s| {
            if fails {
                s["createFails"] = json!("GraphQL: Name already exists");
            } else {
                s.as_object_mut().unwrap().remove("createFails");
            }
        });
        assert!(
            said(
                x.repos
                    .create_repo(None, &broken, Some("o"), "x", true)
                    .await
            )
            .contains("has a .git that git can't use")
        );
        assert!(exists(&format!("{broken}/.git/HEAD.saved")));
        assert!(!exists(&format!("{broken}/.git/HEAD")));
    }
    assert_eq!(create_calls().len(), calls);

    // A folder that isn't there inside a repository isn't left behind when it's turned down.
    assert!(
        said(
            x.repos
                .create_repo(None, &format!("{old}/not/yet"), None, "yet", true)
                .await
        )
        .contains("is inside the repository")
    );
    assert!(!exists(&format!("{old}/not")));
    // Refused before gh runs: an origin already there, a folder inside a repository, a bad owner.
    assert!(
        said(x.repos.create_repo(None, &old, None, "again", true).await)
            .contains("already has a remote called origin")
    );
    mkdir(&format!("{old}/sub"));
    assert!(
        said(
            x.repos
                .create_repo(None, &format!("{old}/sub"), None, "sub", true)
                .await
        )
        .contains("is inside the repository")
    );
    assert!(
        x.repos
            .create_repo(None, &format!("{dir}/bad"), Some("-o"), "bad", true)
            .await
            .is_err()
    );
    assert!(!exists(&format!("{dir}/bad")));
    assert_eq!(create_calls().len(), calls);
}

#[tokio::test]
async fn cant_run_a_gh_that_isnt_there() {
    let fake = FakeGitHub::new(json!({}));
    let x = board_on("/nonexistent/gh", fake);
    let dir = x.b.temp_dir();
    assert!(
        said(
            x.repos
                .create_repo(None, &format!("{dir}/no-gh"), None, "x", true)
                .await
        )
        .contains("gh")
    );
    assert!(!exists(&format!("{dir}/no-gh")));
    assert!(
        x.repos
            .clone_repo(None, "o/r", &format!("{dir}/no-gh-clone"))
            .await
            .is_err()
    );
    assert!(!exists(&format!("{dir}/no-gh-clone")));
}

fn clone_input(v: Value) -> CloneProject {
    serde_json::from_value(v).unwrap()
}

// a_folder_being_cloned_into_waits_for_that_clone_and_isnt_added_twice
#[tokio::test]
async fn clones_a_repository_into_the_profiles_clone_folder_once_however_its_folder_is_written() {
    let scratch = TestBoard::new();
    let src = sources(&scratch, &["r", "slow"]);
    let x = board(
        json!({ "repos": { "o/r": { "source": src["r"] }, "o/slow": { "source": src["slow"] } } }),
    );
    let dir = x.b.temp_dir();
    let profile = x.b.profile("p");
    x.b.update_profile(&profile.id, |p| p.clone_dir = Some(format!("{dir}/clones")));
    let id = profile.id.clone();
    // By default into the profile's clone folder, named after the repository.
    let p = x
        .repos
        .clone_project(&clone_input(
            json!({ "profile_id": id, "repo": "o/r", "key": "rr" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        (p.name.as_str(), p.key.as_str(), p.repo_path.as_str()),
        ("r", "RR", format!("{dir}/clones/r").as_str())
    );
    assert_eq!(read(&format!("{dir}/clones/r/README")), "r");
    // A second time it's the project already.
    let again = x
        .repos
        .clone_project(&clone_input(json!({ "profile_id": id, "repo": "o/r" })))
        .await;
    assert_eq!(tag(&again), "Conflict");
    assert!(said(again).contains("already the project \"r\""));
    // Its key is checked before cloning anything.
    let other = format!("{dir}/other");
    assert!(
        said(
            x.repos
                .clone_project(&clone_input(
                    json!({ "profile_id": id, "repo": "o/other", "repo_path": other, "key": "RR" })
                ))
                .await
        )
        .contains("already has the key RR")
    );
    assert!(
        said(
            x.repos
                .clone_project(&clone_input(
                    json!({ "profile_id": id, "repo": "o/other", "repo_path": other, "key": "S" })
                ))
                .await
        )
        .contains("scratch")
    );
    assert!(
        said(
            x.repos
                .clone_project(&clone_input(json!({ "profile_id": id, "repo": "nope" })))
                .await
        )
        .contains("OWNER/REPO")
    );
    assert!(!exists(&other));

    // Two requests for one folder, however it's written (a symlink to a folder above it, a folder that isn't there
    // and `..`), are one clone and one project: the second waits for the first and finds its project.
    mkdir(&format!("{dir}/real"));
    std::os::unix::fs::symlink(format!("{dir}/real"), format!("{dir}/alias")).unwrap();
    for (given, folder) in [
        ("alias/new/slow", "real/new/slow"),
        ("missing/../alias/other/slow", "real/other/slow"),
    ] {
        let input = clone_input(
            json!({ "profile_id": id, "repo": "o/slow", "repo_path": format!("{dir}/{given}") }),
        );
        let (a, b) = tokio::join!(x.repos.clone_project(&input), x.repos.clone_project(&input));
        let ok = [&a, &b].iter().filter(|r| r.is_ok()).count();
        assert_eq!(ok, 1, "{given}");
        let refused = if a.is_err() { a } else { b };
        assert_eq!(tag(&refused), "Conflict", "{given}");
        assert!(said(refused).contains("already the project \"slow\""));
        let projects: Vec<_> =
            x.b.db
                .read(|c| project::list(c, &id))
                .unwrap()
                .into_iter()
                .filter(|p| p.repo_path == format!("{dir}/{folder}"))
                .collect();
        assert_eq!(projects.len(), 1, "{given}");
    }
}

fn create_input(id: &str, more: Value) -> NewGithubProject {
    let mut v = json!({ "profile_id": id, "visibility": "private" });
    if let Value::Object(m) = more {
        for (k, val) in m {
            v[k] = val;
        }
    }
    serde_json::from_value(v).unwrap()
}

// creates_a_github_repository_and_adds_the_folder_as_a_project
#[tokio::test]
async fn creates_a_github_repository_and_adds_the_folder_as_a_project() {
    let x = board(json!({}));
    let dir = x.b.temp_dir();
    let profile = x.b.profile("p");
    let id = profile.id.clone();
    let path = |n: &str| format!("{dir}/projects/{n}");
    let calls = || -> Vec<String> {
        x.fake
            .calls()
            .into_iter()
            .map(|(a, _)| a)
            .filter(|a| a.split(' ').nth(1) == Some("create"))
            .collect()
    };
    let made = x
        .repos
        .create_project(&create_input(
            &id,
            json!({ "repo_path": path("one"), "owner": "o", "key": "ab" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        (
            made.project.name.as_str(),
            made.project.key.as_str(),
            made.github.full_name.as_str()
        ),
        ("one", "AB", "o/one")
    );
    assert!(calls().join("\n").contains("repo create o/one --private"));
    assert!(exists(&format!("{}/.git", path("one"))));
    // The repository can be named differently from the folder, and be public.
    let made = x
        .repos
        .create_project(&create_input(
            &id,
            json!({ "repo_path": path("two"), "repo_name": "other", "owner": "o", "visibility": "public", "name": "Two" }),
        ))
        .await
        .unwrap();
    assert_eq!(
        (made.project.name.as_str(), made.github.full_name.as_str()),
        ("Two", "o/other")
    );
    assert!(calls().join("\n").contains("repo create o/other --public"));

    // Checked before anything is made: the name, the path, the key, and a project there already.
    let before = calls().len();
    let refused = |more: Value| {
        let input = create_input(&id, more);
        let repos = x.repos.clone();
        async move { said(repos.create_project(&input).await) }
    };
    assert!(
        refused(json!({ "repo_path": path("x"), "repo_name": "a b" }))
            .await
            .contains("repository's name")
    );
    assert!(
        refused(json!({ "repo_path": "x" }))
            .await
            .contains("absolute")
    );
    assert!(
        refused(json!({ "repo_path": path("x"), "key": "AB" }))
            .await
            .contains("already has the key AB")
    );
    assert!(
        refused(json!({ "repo_path": path("one") }))
            .await
            .contains("already the project \"one\"")
    );
    assert_eq!(calls().len(), before);
    assert!(!exists(&path("x")));
    // A repository GitHub refuses adds no project and leaves nothing behind.
    x.fake.update(|s| {
        s["createFails"] = json!("GraphQL: Name already exists on this account (createRepository)")
    });
    assert!(
        refused(json!({ "repo_path": path("fails") }))
            .await
            .contains("Name already exists")
    );
    assert!(!exists(&path("fails")));
    assert_eq!(x.b.db.read(|c| project::list(c, &id)).unwrap().len(), 2);
}
