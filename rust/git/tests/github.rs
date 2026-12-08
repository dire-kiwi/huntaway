//! The github area on the fake gh (src/bin/fake-gh.rs, the port of packages/testing's): the cases of
//! apps/server/src/github/Gh.test.ts, PullRequests.test.ts, PrWatch.test.ts and merge/MergedWatcher.test.ts that run
//! gh and git, against repositories in temp folders. Never the real gh.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use huntaway_board::Areas;
use huntaway_git::Git;
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::gh::{Gh, GhCallOptions, GhConfig, GhRun, MergePoll};
use huntaway_git::github::merged_watcher::MergedWatcher;
use huntaway_git::github::pr_watch::PrWatch;
use huntaway_git::github::pr_watch::target::parse_target;
use huntaway_git::github::pull_requests::PullRequests;
use huntaway_git::github_access::GitHubAccess;
use huntaway_shared::gh::parse_account;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::json::Status;
use serde_json::{Map, Value, json};
use tempfile::TempDir;

/// git with none of the user's own configuration: what the board's git runs with here.
const PLAIN_GIT: &[(&str, &str)] = &[
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
];

/// A fake GitHub in a temp folder: its state's file and the `gh` that answers from it.
pub struct FakeGitHub {
    pub dir: TempDir,
    pub path: PathBuf,
    pub bin: String,
}

impl FakeGitHub {
    pub fn new(state: Value) -> FakeGitHub {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github.json");
        std::fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let bin = dir.path().join("gh");
        huntaway_platform::proc::write_executable(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
                path.display(),
                env!("CARGO_BIN_EXE_fake-gh")
            ),
        )
        .unwrap();
        FakeGitHub {
            bin: bin.to_string_lossy().into_owned(),
            dir,
            path,
        }
    }

    pub fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(&self.path).unwrap()).unwrap()
    }

    pub fn calls(&self) -> Vec<Value> {
        self.state()["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The calls' arguments, gh's help reads aside.
    pub fn asked(&self) -> Vec<String> {
        self.calls()
            .iter()
            .map(|c| {
                c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|a| !a.contains("--help"))
            .collect()
    }

    pub fn pull(&self, repo: &str, n: i64) -> Value {
        self.state()["repos"][repo]["pulls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["number"] == json!(n))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// A pull request with what a test doesn't say filled in: open, `head` into main.
pub fn fake_pull(number: i64, head: &str, more: Value) -> Value {
    let mut p = json!({ "title": format!("PR {number}"), "body": "", "state": "OPEN", "base": "main", "number": number, "head": head });
    if let Value::Object(m) = more {
        for (k, v) in m {
            p[k] = v;
        }
    }
    p
}

fn me() -> Value {
    json!({ "host": "github.com", "login": "me", "token": "tok-me" })
}

fn other() -> Value {
    json!({ "host": "github.com", "login": "other", "token": "tok-other", "active": true })
}

/// `Gh` over `fake`, the agents' environment `env` over plain git's.
fn gh_over(fake: &FakeGitHub, env: &[(&str, &str)], exe: Option<&str>) -> (Arc<Gh>, TempDir) {
    let root = tempfile::tempdir().unwrap();
    let mut agent_env: Vec<(String, Option<String>)> = PLAIN_GIT
        .iter()
        .chain(env)
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    agent_env.extend(
        GIT_ENV[..4]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))),
    );
    let config = GhConfig {
        gh_bin: fake.bin.clone(),
        path: std::env::var("PATH").unwrap_or_default(),
        cache_dir: root.path().join("cache"),
        data_dir: root.path().join("data"),
        exe: exe.map(str::to_owned),
        home: root.path().to_string_lossy().into_owned(),
        agent_env: agent_env.clone(),
    };
    (Arc::new(Gh::new(config, Git::new(agent_env))), root)
}

fn run_in(cwd: Option<&str>, account: Option<&str>, gate: Option<&str>) -> GhRun {
    let gate = gate.map(str::to_owned);
    GhRun {
        cwd: cwd.map(str::to_owned),
        account: account.and_then(parse_account),
        merge_gate: Arc::new(move || {
            let g = gate.clone();
            Box::pin(async move { g })
        }),
    }
}

fn args(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => unreachable!(),
    }
}

/// A repository at `<dir>/work` on branch main with a commit, and a bare one at `<dir>/remote.git`.
fn work_and_bare(dir: &str) -> (String, String) {
    let bare = format!("{dir}/remote.git");
    let work = format!("{dir}/work");
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "--bare", &bare]);
    git(dir, &["init", "-q", "-b", "main", &work]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "x"]);
    (work, bare)
}

fn exec_script(path: &str, text: &str) {
    huntaway_platform::proc::write_executable(path, text).unwrap();
}

#[tokio::test]
async fn acts_as_the_tasks_account_and_no_other_with_a_config_folder_of_its_own_that_goes_after() {
    let fake = FakeGitHub::new(json!({
        "accounts": [me(), other()],
        "repos": { "o/r": { "pulls": [fake_pull(1, "x", json!({}))] } },
    }));
    let (gh, _root) = gh_over(
        &fake,
        &[("GH_TOKEN", "ambient"), ("GITHUB_TOKEN", "ambient")],
        None,
    );
    let out = gh
        .run(
            "pr_view",
            &args(json!({ "pr": "1", "repo": "o/r" })),
            &run_in(None, Some("me"), None),
        )
        .await
        .unwrap();
    assert!(!out.failed, "{}", out.text);
    assert!(out.text.contains("\"title\": \"PR 1\""), "{}", out.text);
    let calls: Vec<Value> = fake
        .calls()
        .into_iter()
        .filter(|c| !c["args"].as_array().unwrap().contains(&json!("--help")))
        .collect();
    assert_eq!(
        calls[0]["args"],
        json!(["auth", "token", "--hostname=github.com", "--user=me"])
    );
    let view = &calls[1];
    assert_eq!(view["as"], "me");
    assert_eq!(view["envToken"], false);
    assert_eq!(
        [&view["host"], &view["repo"]],
        [&json!("github.com"), &json!("o/r")]
    );
    assert_eq!(view["configModes"], json!(["700", "600"]));
    assert_eq!(view["dbus"], "disabled:");
    assert!(!exists(view["configDir"].as_str().unwrap()));
    // Without an account, gh's active one.
    gh.run(
        "pr_view",
        &args(json!({ "pr": "1", "repo": "o/r" })),
        &run_in(None, None, None),
    )
    .await
    .unwrap();
    let plain = fake.calls().last().cloned().unwrap();
    assert_eq!(
        [&plain["as"], &plain["configDir"]],
        [&json!("other"), &Value::Null]
    );
    let why = gh
        .run(
            "pr_view",
            &args(json!({ "pr": "1", "repo": "o/r" })),
            &run_in(None, Some("nobody"), None),
        )
        .await
        .unwrap_err()
        .message;
    assert!(
        why.contains("the GitHub account nobody isn't signed in to gh on this host"),
        "{why}"
    );
}

#[tokio::test]
async fn checks_where_a_command_goes_with_ghs_own_help_read_once() {
    let fake = FakeGitHub::new(json!({
        "accounts": [me()],
        "help": {
            "pr view": "USAGE\n  gh pr view [<number> | <url> | <branch>] [flags]\n\nFLAGS\n  -c, --comments   View pull request comments\n",
            "repo edit": "USAGE\n  gh repo edit [<repository>] [flags]\n\nFLAGS\n  -h, --homepage URL   Repository home page URL\n",
        },
    }));
    let (gh, _root) = gh_over(&fake, &[], None);
    let r = run_in(None, Some("me"), None);
    for a in [
        json!(["pr", "view", "https://evil.example.com/o/r/pull/1"]),
        json!(["pr", "view", "-c", "https://evil.example.com/o/r/pull/2"]),
    ] {
        let why = gh
            .run("gh", &args(json!({ "args": a })), &r)
            .await
            .unwrap_err()
            .message;
        assert!(why.contains("not evil.example.com"), "{why}");
    }
    let _ = gh
        .run(
            "gh",
            &args(json!({ "args": ["repo", "edit", "o/r", "--homepage", "https://example.com"] })),
            &r,
        )
        .await;
    let helped: Vec<String> = fake
        .calls()
        .iter()
        .filter(|c| c["args"].as_array().unwrap().contains(&json!("--help")))
        .map(|c| {
            c["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert_eq!(helped, ["pr view --help", "repo edit --help"]);
}

#[tokio::test]
async fn a_merge_the_board_hasnt_approved_never_runs_gh() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": { "pulls": [fake_pull(1, "x", json!({}))] } },
    }));
    let (gh, _root) = gh_over(&fake, &[], None);
    let r = run_in(None, None, Some("Merging is disabled: not approved"));
    for (tool, a) in [
        (
            "gh",
            json!({ "args": ["pr", "--repo=o/r", "merge", "1", "--merge"] }),
        ),
        ("gh", json!({ "args": ["pr", "-R", "o/r", "merge", "1"] })),
        (
            "gh",
            json!({ "args": ["pr", "merge", "1", "--repo", "o/r"] }),
        ),
        (
            "api",
            json!({ "endpoint": "repos/o/r/pulls/1/merge", "method": "PUT" }),
        ),
        (
            "gh",
            json!({ "args": ["api", "graphql", "--method", "POST", "--input", "/x/payload.json"] }),
        ),
        (
            "gh",
            json!({ "args": ["api", "graphql", "-F", "query=@/x/query.graphql"] }),
        ),
        ("pr_merge", json!({ "pr": "https://github.com/o/r/pull/1" })),
    ] {
        let out = gh.run(tool, &args(a), &r).await.unwrap();
        assert!(
            out.failed && out.text.contains("not approved"),
            "{tool}: {}",
            out.text
        );
    }
    assert!(fake.calls().is_empty(), "gh ran");
    let out = gh
        .run(
            "gh",
            &args(json!({ "args": ["pr", "view", "1", "--repo", "o/r"] })),
            &r,
        )
        .await
        .unwrap();
    assert!(!out.failed);
    assert_eq!(fake.calls().len(), 1);
    assert_eq!(fake.pull("o/r", 1)["state"], "OPEN");
}

#[tokio::test]
async fn runs_gh_reporting_a_failure_with_ghs_exit_and_nothing_printed_as_done() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "routes": { "release list": { "stdout": "" } },
        "repos": { "o/r": { "pulls": [fake_pull(2, "y", json!({ "checks": [{ "name": "ci", "state": "PENDING", "bucket": "pending" }] }))] } },
    }));
    let (gh, _root) = gh_over(&fake, &[], None);
    let r = run_in(None, None, None);
    let failed = gh
        .run("gh", &args(json!({ "args": ["no-such-command"] })), &r)
        .await
        .unwrap();
    assert!(failed.failed);
    assert!(
        failed.text.contains(
            "unknown command \"no-such-command\" for \"gh\"\n\n(gh exited with exit status: 1)"
        ),
        "{}",
        failed.text
    );
    let done = gh
        .run("gh", &args(json!({ "args": ["release", "list"] })), &r)
        .await
        .unwrap();
    assert_eq!((done.text.as_str(), done.failed), ("Done.", false));
    let checks = gh
        .run("pr_checks", &args(json!({ "pr": "2", "repo": "o/r" })), &r)
        .await
        .unwrap();
    assert!(!checks.failed, "{}", checks.text);
    assert!(checks.text.contains("\"bucket\": \"pending\""));
    let why = gh
        .run(
            "pr_view",
            &args(json!({})),
            &run_in(Some("/nonexistent/dir"), None, None),
        )
        .await
        .unwrap_err()
        .message;
    assert!(why.contains("/nonexistent/dir is not a directory"), "{why}");
}

#[tokio::test]
async fn pr_merge_merges_a_stacked_pull_request_with_merge_async() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": {
            "pulls": [
                fake_pull(6, "a", json!({ "stack": 4, "state": "MERGED", "merged_at": "2026-11-09T00:00:00Z" })),
                fake_pull(7, "b", json!({ "stack": 4, "mergeAsync": "pending" })),
                fake_pull(8, "c", json!({ "stack": 5 })),
                fake_pull(9, "d", json!({})),
            ],
            "stacks": { "4": [6, 7], "5": [7, 8] },
        } },
    }));
    let (gh, _root) = gh_over(&fake, &[], None);
    gh.set_merge_poll(MergePoll {
        every: Duration::ZERO,
        for_: Duration::from_secs(60),
    });
    let r = run_in(None, None, None);
    let merge = |a: Value| {
        let gh = gh.clone();
        let r = r.clone();
        async move { gh.run("pr_merge", &args(a), &r).await.unwrap() }
    };
    let out = merge(json!({ "pr": "https://github.com/o/r/pull/8" })).await;
    assert!(
        out.failed
            && out
                .text
                .starts_with("#7, below #8 in its stack on GitHub, isn't merged yet"),
        "{}",
        out.text
    );
    let out = merge(json!({ "pr": "https://github.com/o/r/pull/7", "auto": true })).await;
    assert!(
        out.failed && out.text.contains("doesn't auto-merge those yet"),
        "{}",
        out.text
    );
    let out = merge(json!({ "pr": "https://github.com/o/r/pull/7", "method": "squash" })).await;
    assert!(
        !out.failed && out.text.starts_with("Merged #7 (in a stack on GitHub, #4"),
        "{}",
        out.text
    );
    let p7 = fake.pull("o/r", 7);
    assert_eq!(
        [&p7["state"], &p7["mergeMethod"]],
        [&json!("MERGED"), &json!("squash")]
    );
    let out = merge(json!({ "pr": "https://github.com/o/r/pull/9" })).await;
    assert!(!out.failed, "{}", out.text);
    let merges: Vec<String> = fake
        .asked()
        .into_iter()
        .filter(|c| c.contains("merge") && !c.starts_with("pr view"))
        .collect();
    assert_eq!(
        merges,
        [
            "api -X PUT repos/o/r/pulls/7/merge-async -f merge_method=squash",
            "api repos/o/r/pulls/7/merge-async/u7",
            "pr merge 9 --repo=o/r --merge",
        ]
    );
}

#[tokio::test]
async fn a_waits_shell_gets_gh_through_gh_run_and_no_token() {
    let fake = FakeGitHub::new(
        json!({ "accounts": [{ "host": "ghe.example.com", "login": "me", "token": "tok" }] }),
    );
    let exe = "/opt/it's/huntaway";
    let (gh, root) = gh_over(&fake, &[], Some(exe));
    let shim = root
        .path()
        .join("data/gh-shim")
        .to_string_lossy()
        .into_owned();
    let env = gh.shell_env(Some("ghe.example.com/me")).await.unwrap();
    let get = |k: &str| env.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    assert!(get("PATH").unwrap().starts_with(&format!("{shim}:")));
    assert_eq!(
        get("HUNTAWAY_GH_ACCOUNT").as_deref(),
        Some("ghe.example.com/me")
    );
    assert_eq!(get("HUNTAWAY_GH_BIN"), Some(fake.bin.clone()));
    assert!(
        env.iter()
            .all(|(k, v)| !["GH_TOKEN", "GITHUB_TOKEN"].contains(&k.as_str()) && v != "tok")
    );
    assert_eq!(
        read(&format!("{shim}/gh")),
        "#!/bin/sh\nexec '/opt/it'\\''s/huntaway' gh-run \"$@\"\n"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(format!("{shim}/gh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    assert!(gh.shell_env(None).await.unwrap().is_empty());
    let why = gh
        .shell_env(Some("ghe.example.com/missing"))
        .await
        .unwrap_err()
        .message;
    assert!(why.contains("isn't signed in to gh"), "{why}");
}

#[tokio::test]
async fn pushes_are_checked_at_every_url_git_would_push_to() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let (gh, root) = gh_over(&fake, &[], None);
    let (work, _) = work_and_bare(&root.path().join("w").to_string_lossy());
    git(&work, &["remote", "add", "two", "git@github.com:o/r.git"]);
    git(
        &work,
        &[
            "config",
            "--add",
            "remote.two.pushurl",
            "git@github.com:o/r.git",
        ],
    );
    git(
        &work,
        &[
            "config",
            "--add",
            "remote.two.pushurl",
            "https://evil.example.com/o/r.git",
        ],
    );
    git(
        &work,
        &[
            "remote",
            "add",
            "rewritten",
            "https://ghe.example.com/o/r.git",
        ],
    );
    git(
        &work,
        &[
            "config",
            "url.https://evil.example.com/.pushInsteadOf",
            "https://ghe.example.com/",
        ],
    );
    git(
        &work,
        &[
            "remote",
            "add",
            "login",
            "https://other:other-token@github.com/o/r.git",
        ],
    );
    git(
        &work,
        &["remote", "add", "user", "https://other@github.com/o/r.git"],
    );
    let push = |remote: &str| {
        let gh = gh.clone();
        let r = run_in(Some(&work), Some("me"), None);
        let a = args(json!({ "remote": remote, "branch": "main" }));
        async move { gh.run("git_push", &a, &r).await.unwrap_err().message }
    };
    assert!(push("two").await.contains("not evil.example.com"));
    assert!(push("rewritten").await.contains("not evil.example.com"));
    assert!(push("login").await.contains("has a login in it"));
    assert!(push("user").await.contains("has a login in it"));
    assert!(
        push("https://github.com/o/r.git")
            .await
            .contains("there's no remote named https://github.com/o/r.git")
    );
    assert!(push("--all").await.contains("bad remote or branch"));
}

/// The user's own SSH command: a script that serves a push from `bare`, logging what it was asked for.
fn fake_ssh(dir: &str, bare: &str, log: &str) -> Vec<(String, String)> {
    let ssh = format!("{dir}/fake-ssh");
    exec_script(
        &ssh,
        &format!(
            "#!/bin/sh\nfor a; do last=\"$a\"; done\necho \"$last\" >> '{log}'\nexec git receive-pack '{bare}'\n"
        ),
    );
    vec![
        ("GIT_SSH_COMMAND".into(), ssh),
        ("GIT_SSH_VARIANT".into(), "ssh".into()),
    ]
}

#[tokio::test]
async fn pushes_dont_run_the_repositorys_hooks_and_paths_on_this_machine_are_refused() {
    let fake = FakeGitHub::new(json!({}));
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_string_lossy().into_owned();
    let (work, bare) = work_and_bare(&d);
    git(
        &work,
        &[
            "remote",
            "add",
            "origin",
            "ssh://git@example.invalid/o/r.git",
        ],
    );
    let ran = format!("{d}/ran");
    for hook in ["pre-push", "reference-transaction"] {
        exec_script(
            &format!("{work}/.git/hooks/{hook}"),
            &format!("#!/bin/sh\ntouch '{ran}'\n"),
        );
    }
    let ssh = fake_ssh(&d, &bare, &format!("{d}/log"));
    let env: Vec<(&str, &str)> = ssh.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (gh, _root) = gh_over(&fake, &env, None);
    let out = gh
        .run(
            "git_push",
            &args(json!({ "branch": "main", "dir": work })),
            &run_in(Some(&work), None, None),
        )
        .await
        .unwrap();
    assert!(!out.failed, "{}", out.text);
    assert!(!exists(&ran), "a hook ran");
    assert_eq!(git(&bare, &["rev-parse", "main"]).len(), 40);
    // A push to a path on this machine (the work's own hooks gone: the test's git runs them).
    for hook in ["pre-push", "reference-transaction"] {
        std::fs::remove_file(format!("{work}/.git/hooks/{hook}")).unwrap();
    }
    exec_script(
        &format!("{bare}/hooks/pre-receive"),
        &format!("#!/bin/sh\nenv > '{ran}'\n"),
    );
    for url in [bare.clone(), format!("file://{bare}")] {
        let _ = git_ok(&work, &["remote", "remove", "origin"]);
        git(&work, &["remote", "add", "origin", &url]);
        let out = gh
            .run(
                "git_push",
                &args(json!({ "branch": "main" })),
                &run_in(Some(&work), None, None),
            )
            .await
            .unwrap();
        assert!(
            out.failed && out.text.contains("not allowed"),
            "{url}: {}",
            out.text
        );
        assert!(!exists(&ran), "{url}: its hook ran");
    }
}

#[tokio::test]
async fn a_repositorys_own_config_cant_run_a_command_through_the_gh_tools() {
    let fake = FakeGitHub::new(json!({}));
    let (gh, root) = gh_over(&fake, &[], None);
    let d = root.path().join("w").to_string_lossy().into_owned();
    let (work, _) = work_and_bare(&d);
    git(
        &work,
        &["remote", "add", "origin", "ssh://git@127.0.0.1:1/o/r.git"],
    );
    let ran = format!("{d}/ran");
    git(
        &work,
        &[
            "config",
            "core.sshCommand",
            &format!("sh -c 'env > {ran}' --"),
        ],
    );
    let r = run_in(Some(&work), None, None);
    let refused = |tool: &str, a: Value| {
        let gh = gh.clone();
        let r = r.clone();
        let tool = tool.to_owned();
        async move { gh.run(&tool, &args(a), &r).await.unwrap_err().message }
    };
    assert!(
        refused("git_push", json!({ "branch": "main" }))
            .await
            .contains("core.sshcommand")
    );
    assert!(!exists(&ran), "the repository's ssh command ran");
    assert!(
        refused("gh", json!({ "args": ["pr", "view", "1"] }))
            .await
            .contains("core.sshcommand")
    );
    git(&work, &["config", "--unset", "core.sshCommand"]);
    for (k, v) in [
        ("remote.origin.receivepack", "touch x"),
        ("http.proxy", "http://127.0.0.1:1"),
        ("http.https://github.com/.sslVerify", "false"),
        ("protocol.ext.allow", "always"),
        ("core.alternateRefsCommand", "touch x"),
        ("submodule.sub.update", "!touch x"),
    ] {
        git(&work, &["config", k, v]);
        assert!(
            refused("git_push", json!({ "branch": "main" }))
                .await
                .contains(&k.to_lowercase()),
            "{k}"
        );
        git(&work, &["config", "--unset", k]);
    }
    assert!(
        refused(
            "gh",
            json!({ "args": ["pr", "checkout", "1", "--recurse-submodules"] })
        )
        .await
        .contains("--recurse-submodules")
    );
}

#[tokio::test]
async fn pushes_over_https_with_the_accounts_token_and_fetches_use_only_its_credentials() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let (gh, root) = gh_over(&fake, &[], None);
    let d = root.path().join("w").to_string_lossy().into_owned();
    std::fs::create_dir_all(&d).unwrap();
    git(&d, &["init", "-q"]);
    git(&d, &["config", "http.extraHeader", "Authorization: wrong"]);
    let env = gh
        .fetch_env(&d, Some("me"), "https://github.com/o/r.git")
        .await;
    let get = |k: &str| env.get(k).cloned().flatten();
    assert_eq!(get("HUNTAWAY_GH_GIT_TOKEN").as_deref(), Some("tok-me"));
    let settings: Vec<(String, String)> =
        (0..get("GIT_CONFIG_COUNT").unwrap().parse::<usize>().unwrap())
            .map(|i| {
                (
                    get(&format!("GIT_CONFIG_KEY_{i}")).unwrap(),
                    get(&format!("GIT_CONFIG_VALUE_{i}")).unwrap(),
                )
            })
            .collect();
    assert!(
        settings.contains(&("http.extraheader".into(), String::new())),
        "{settings:?}"
    );
    assert!(settings.contains(&("credential.https://github.com.helper".into(), String::new())));
    // Other hosts, SSH and no account: git's own.
    assert!(
        gh.fetch_env(&d, Some("me"), "https://gitlab.com/o/r.git")
            .await
            .is_empty()
    );
    assert!(
        gh.fetch_env(&d, Some("me"), "git@github.com:o/r.git")
            .await
            .is_empty()
    );
    assert!(
        gh.fetch_env(&d, None, "https://github.com/o/r.git")
            .await
            .is_empty()
    );
    // Not signed in: no helper at all.
    let none = gh
        .fetch_env(&d, Some("nobody"), "https://github.com/o/r.git")
        .await;
    assert!(!none.contains_key("HUNTAWAY_GH_GIT_TOKEN"));
    assert!(
        none.values()
            .any(|v| v.as_deref() == Some("credential.https://github.com.helper"))
    );
}

#[tokio::test]
async fn reads_a_pull_request_as_the_git_area_needs_it() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": { "pulls": [fake_pull(3, "feature", json!({ "headOid": "abc" }))] } },
    }));
    let (gh, root) = gh_over(&fake, &[], None);
    let access = GitHubAccessLive { gh };
    let d = root.path().to_string_lossy().into_owned();
    let pr = access
        .pull_request(&d, None, "3", Some("o/r"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pr.head_ref_name.as_str(), pr.head_ref_oid.as_str()),
        ("feature", "abc")
    );
    assert_eq!(pr.url, "https://github.com/o/r/pull/3");
    assert_eq!(
        access
            .pull_request(&d, None, "nothing-here", Some("o/r"))
            .await
            .unwrap(),
        None
    );
    assert!(
        access
            .pull_request(&d, None, "3", Some("o/missing"))
            .await
            .is_err()
    );
}

// ---- pull requests (PullRequests.test.ts, PrWatch.test.ts, MergedWatcher.test.ts) ------------------------------

struct Board {
    b: TestBoard,
    gh: Arc<Gh>,
    prs: Arc<PrWatch>,
    pull_requests: Arc<PullRequests>,
    areas: Arc<Areas>,
    _root: TempDir,
}

fn board(fake: &FakeGitHub) -> Board {
    let (gh, root) = gh_over(fake, &[], None);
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
    let prs = Arc::new(PrWatch::new(gh.clone(), b.base.clone()));
    let pull_requests = Arc::new(PullRequests::new(gh.clone(), b.base.clone(), areas.clone()));
    Board {
        b,
        gh,
        prs,
        pull_requests,
        areas,
        _root: root,
    }
}

#[tokio::test]
async fn finds_a_tasks_pull_request_in_the_repository_its_pushed_to_and_keeps_it() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": { "pulls": [fake_pull(5, "ia/t-1", json!({}))] }, "o/mirror": { "pulls": [fake_pull(6, "ia/t-1", json!({}))] } },
    }));
    let w = board(&fake);
    let repo = w.b.repo_on_master(None);
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let project = w.b.project_on(&repo, "T");
    let t =
        w.b.task_with(&project, "t", |t| t.branch = Some("ia/t-1".into()));
    let found = w.pull_requests.find(&t.id).await;
    assert_eq!(found.as_deref(), Some("https://github.com/o/r/pull/5"));
    assert_eq!(
        w.b.get(&t.id).pr_url.as_deref(),
        Some("https://github.com/o/r/pull/5")
    );
    assert!(
        fake.asked()
            .contains(&"pr view ia/t-1 --json url --repo o/r".to_owned()),
        "{:?}",
        fake.asked()
    );
    // Once it has one, it isn't looked up again.
    let n = fake.calls().len();
    assert_eq!(w.pull_requests.find(&t.id).await, None);
    assert_eq!(fake.calls().len(), n);
    // Pushed elsewhere: looked up there.
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:o/mirror.git",
        ],
    );
    let t2 =
        w.b.task_with(&project, "t2", |t| t.branch = Some("ia/t-1".into()));
    assert_eq!(
        w.pull_requests.find(&t2.id).await.as_deref(),
        Some("https://github.com/o/mirror/pull/6")
    );
    // No branch: nothing.
    let t3 = w.b.task(&project, "t3");
    assert_eq!(w.pull_requests.find(&t3.id).await, None);
}

#[tokio::test]
async fn unmerged_work_and_approval() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": { "pulls": [
            fake_pull(1, "a", json!({ "state": "MERGED" })),
            fake_pull(2, "b", json!({ "reviewDecision": "APPROVED" })),
            fake_pull(3, "c", json!({ "reviews": [{ "author": "x", "state": "CHANGES_REQUESTED", "authorAssociation": "MEMBER" }] })),
        ] } },
    }));
    let w = board(&fake);
    let repo = w.b.repo_on_master(None);
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let project = w.b.project_on(&repo, "T");
    let t = w.b.task(&project, "t");
    // No work: nothing unmerged.
    assert!(!w.pull_requests.unmerged(&w.b.get(&t.id)).await);
    let set = w.b.worktrees.setup(&t.id, true).await.unwrap();
    let wt = set.worktree_path.clone().unwrap();
    commit_file(&wt, "notes");
    assert!(w.pull_requests.unmerged(&w.b.get(&t.id)).await);
    w.b.set(&t.id, |r| {
        r.pr_url = Some("https://github.com/o/r/pull/2".into())
    });
    assert!(w.pull_requests.unmerged(&w.b.get(&t.id)).await);
    w.b.set(&t.id, |r| {
        r.pr_url = Some("https://github.com/o/r/pull/1".into())
    });
    assert!(!w.pull_requests.unmerged(&w.b.get(&t.id)).await);
    // Approval, where the project asks for it.
    use huntaway_board::tasks::facts::PrApproval;
    let task = w.b.get(&t.id);
    assert_eq!(
        w.pull_requests
            .approval(&task, Some("https://github.com/o/r/pull/2"))
            .await,
        PrApproval::NotRequired
    );
    w.b.update_project(&project.id, |p| p.require_pr_approval = Some(true));
    let ask = |url: Option<&'static str>| {
        let pr = w.pull_requests.clone();
        let task = task.clone();
        async move { pr.approval(&task, url).await }
    };
    assert_eq!(
        ask(Some("https://github.com/o/r/pull/2")).await,
        PrApproval::Required {
            url: Some("https://github.com/o/r/pull/2".into()),
            approved: true,
            error: None
        }
    );
    assert_eq!(
        ask(Some("https://github.com/o/r/pull/3")).await,
        PrApproval::Required {
            url: Some("https://github.com/o/r/pull/3".into()),
            approved: false,
            error: None
        }
    );
    assert!(matches!(
        ask(None).await,
        PrApproval::Required {
            approved: false,
            error: Some(_),
            ..
        }
    ));
    let _ = &w.areas;
}

#[tokio::test]
async fn reads_a_pull_request_keeps_its_checks_on_the_task_and_whats_news() {
    let fake = FakeGitHub::new(json!({
        "accounts": [me(), other()],
        "repos": { "o/r": {
            "pulls": [fake_pull(4, "b", json!({
                "headOid": "h1",
                "checks": [
                    { "name": "lint", "state": "FAILURE", "bucket": "fail", "workflow": "ci", "id": 77, "required": true },
                    { "name": "test", "state": "SUCCESS", "bucket": "pass", "workflow": "ci" },
                ],
                "comments": [{ "author": "someone", "body": "old", "authorAssociation": "MEMBER" }],
                "reviewThreads": [{ "path": "a.rs", "comments": [{ "author": "x", "body": "t0" }] }, { "path": "b.rs", "comments": [{ "author": "y", "body": "t1" }] }],
                "threadsPage": 1,
            }))],
            "jobs": { "77": "job\tbuild\t2026-11-01T01:02:03.4567890Z error: it broke\n" },
        } },
    }));
    let w = board(&fake);
    let repo = w.b.repo_on_master(None);
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let project = w.b.project_on(&repo, "T");
    let t = w.b.task_with(&project, "t", |r| {
        r.pr_url = Some("https://github.com/o/r/pull/4".into())
    });
    let reader = w
        .prs
        .reader_for(&w.b.get(&t.id), "https://github.com/o/r/pull/4")
        .unwrap();
    let pr = w.prs.read(&reader).await.unwrap();
    assert_eq!(
        (pr.number, pr.head.as_str(), pr.state.as_str()),
        (4, "h1", "open")
    );
    // Paged review threads: both pages' comments.
    assert_eq!(pr.remarks.len(), 3);
    let wanted: Vec<String> = ["checks_failed", "checks_passed", "comments", "conflicts"]
        .map(String::from)
        .to_vec();
    let news = w
        .prs
        .poll(&t.id, "call-1", &wanted, &reader)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(news["events"], json!(["checks_failed"]));
    assert_eq!(news["checks"]["failed"][0]["name"], "ci / lint");
    let checks = w.b.get(&t.id).pr_checks.unwrap();
    assert_eq!(
        (
            checks.url.as_str(),
            checks.head.as_str(),
            checks.passed,
            checks.failed.len()
        ),
        ("https://github.com/o/r/pull/4", "h1", 1, 1)
    );
    // Kept for the call until it's delivered: the next poll finds it news again.
    assert!(
        w.prs
            .poll(&t.id, "call-2", &wanted, &reader)
            .await
            .unwrap()
            .is_some()
    );
    w.prs.delivered(&t.id, "call-2", "o/r", 4);
    assert!(
        w.prs
            .poll(&t.id, "call-3", &wanted, &reader)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(w.prs.last(&t.id, "o/r", 4)["number"], 4);
    // A failed job's log, as the reader's account.
    let logs = w.prs.failed_logs(&reader, &pr.checks).await;
    assert!(
        matches!(&logs[0], Some(huntaway_prompts::texts::pull_requests::LogResult::Log { text }) if text == "--- build ---\nerror: it broke"),
        "{logs:?}"
    );
    // Every check given that is a job is read: this one has no log on the fake GitHub.
    assert!(
        matches!(&logs[1], Some(huntaway_prompts::texts::pull_requests::LogResult::Unreadable { error }) if error.starts_with("gh failed: HTTP 404")),
        "{logs:?}"
    );
    assert!(
        fake.asked()
            .contains(&"run view --job 77 --log-failed -R o/r".to_owned())
    );
    // An account on another host can't read it; a request names it by number in the task's repository.
    assert!(parse_target("#4", None).is_err());
    let req = w
        .prs
        .request(&w.b.get(&t.id), &json!(4), Some(&["comments".to_owned()]))
        .await
        .unwrap();
    assert_eq!(req.target.url(), "https://github.com/o/r/pull/4");
    assert_eq!(
        req.events,
        ["checks_failed", "checks_passed", "conflicts", "comments"]
    );
    let _ = &w.gh;
}

#[tokio::test]
async fn a_pull_request_merged_on_github_moves_its_task_to_done() {
    let fake = FakeGitHub::new(json!({
        "accounts": [other()],
        "repos": { "o/r": { "pulls": [fake_pull(1, "a", json!({ "state": "MERGED" })), fake_pull(2, "b", json!({ "state": "CLOSED" })), fake_pull(3, "c", json!({}))] } },
    }));
    let w = board(&fake);
    let repo = w.b.repo_on_master(None);
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let project = w.b.project_on(&repo, "T");
    w.b.update_project(&project.id, |p| p.done_when_merged = true);
    let in_review = |n: i64| {
        w.b.task_with(&project, &format!("t{n}"), |r| {
            r.status = Status::InReview;
            r.pr_url = Some(format!("https://github.com/o/r/pull/{n}"));
        })
    };
    let (t1, t2, t3) = (in_review(1), in_review(2), in_review(3));
    let watcher = MergedWatcher::new(
        w.prs.clone(),
        w.b.worktrees.clone(),
        w.areas.clone(),
        Arc::new(|_: &str| false),
    );
    watcher.check().await;
    assert_eq!(w.b.get(&t1.id).status, Status::Done);
    assert_eq!(w.b.get(&t2.id).status, Status::NeedsAttention);
    assert_eq!(
        w.b.get(&t2.id).attention_reason.as_deref(),
        Some("PR #2 was closed on GitHub without being merged")
    );
    assert_eq!(w.b.get(&t3.id).status, Status::InReview);
    assert!(
        w.b.notices(&t1.id)
            .iter()
            .any(|n| n.contains("PR #1 was merged on GitHub"))
    );
    // One query for the three.
    assert_eq!(
        fake.asked()
            .iter()
            .filter(|a| a.starts_with("api graphql"))
            .count(),
        1
    );
    // Acted on once: moved back, it stays.
    w.b.set(&t2.id, |r| r.status = Status::InReview);
    watcher.check().await;
    assert_eq!(w.b.get(&t2.id).status, Status::InReview);
}

#[tokio::test]
async fn the_board_s_own_gh_calls_time_out_and_say_so() {
    let fake = FakeGitHub::new(json!({}));
    let (gh, _root) = gh_over(&fake, &[], None);
    let sleepy = tempfile::tempdir().unwrap();
    let bin = sleepy.path().join("gh").to_string_lossy().into_owned();
    // On SIGTERM it finishes what it's at: waited for, so nothing it does comes after the failure is told.
    let finished = sleepy.path().join("finished");
    exec_script(
        &bin,
        &format!(
            "#!/bin/sh\ntrap 'sleep 0.2; echo > {}; exit 0' TERM\nsleep 30 & wait\n",
            finished.display()
        ),
    );
    let mut config = gh.config.clone();
    config.gh_bin = bin;
    let gh = Gh::new(config, Git::new(vec![]));
    let why = gh
        .gh(
            &["pr".into(), "view".into(), "1".into()],
            &GhCallOptions {
                timeout: Some(Duration::from_secs(1)),
                ..Default::default()
            },
        )
        .await
        .unwrap_err()
        .message;
    assert_eq!(why, "gh pr view timed out after 1s");
    assert!(finished.exists());
}

#[tokio::test]
async fn previews_follow_a_projects_template_but_hand_set_ones_stay() {
    let fake = FakeGitHub::new(json!({}));
    let w = board(&fake);
    let repo = w.b.repo_on_master(None);
    let project = w.b.project_on(&repo, "T");
    let pr = |n: i64| Some(format!("https://github.com/o/r/pull/{n}"));
    let open = w.b.task_with(&project, "open", |r| r.pr_url = pr(1));
    let done = w.b.task_with(&project, "done", |r| {
        r.pr_url = pr(2);
        r.status = Status::Done;
    });
    let mine = w.b.task_with(&project, "mine", |r| {
        r.pr_url = pr(3);
        r.preview_url = Some("https://by-hand.example".into());
    });
    let none = w.b.task(&project, "none");
    w.pull_requests
        .follow_previews(None, Some("https://pr-{pr}.example/{pr}"), &project.id)
        .await;
    assert_eq!(
        w.b.get(&open.id).preview_url.as_deref(),
        Some("https://pr-1.example/1")
    );
    assert_eq!(w.b.get(&done.id).preview_url, None);
    assert_eq!(
        w.b.get(&mine.id).preview_url.as_deref(),
        Some("https://by-hand.example")
    );
    assert_eq!(w.b.get(&none.id).preview_url, None);
    // Its previews move with the template, and go with it.
    w.pull_requests
        .follow_previews(
            Some("https://pr-{pr}.example/{pr}"),
            Some("https://p{pr}.example"),
            &project.id,
        )
        .await;
    assert_eq!(
        w.b.get(&open.id).preview_url.as_deref(),
        Some("https://p1.example")
    );
    w.pull_requests
        .follow_previews(Some("https://p{pr}.example"), None, &project.id)
        .await;
    assert_eq!(w.b.get(&open.id).preview_url, None);
    assert_eq!(
        w.b.get(&mine.id).preview_url.as_deref(),
        Some("https://by-hand.example")
    );
}
