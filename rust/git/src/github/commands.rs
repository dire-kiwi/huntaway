//! The commands the gh tools run (apps/server/src/github/gh/commands.ts; docs/plan/inventory/03-mcp.md 2.10): a tool
//! call's arguments as gh's (or git's), flags always `--flag=value` so a value starting with `-` isn't taken for a
//! flag, and positional targets never starting with `-`. Plain functions.

use serde_json::{Map, Value};

use super::js;

/// A tool call's arguments, as the agent gave them (checked by the tool's schema).
pub type ToolArgs = Map<String, Value>;

/// What a command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Gh,
    Git,
}

impl Program {
    pub fn as_str(self) -> &'static str {
        match self {
            Program::Gh => "gh",
            Program::Git => "git",
        }
    }
}

/// A command to run for a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: Program,
    pub args: Vec<String>,
    /// Exit codes that aren't failures (`gh pr checks` exits 8 while checks are pending).
    pub ok_codes: Vec<i32>,
    /// The call's `repo`, given to gh as `GH_REPO`: not every gh command takes `--repo` (`gh api` doesn't).
    pub repo: Option<String>,
}

fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

/// `a[k]` trimmed, or None when it isn't a string or is blank.
pub fn trimmed_arg(a: &ToolArgs, k: &str) -> Option<String> {
    let t = js::js_trim(a.get(k)?.as_str()?);
    (!t.is_empty()).then(|| t.to_owned())
}

/// The command a call to `tool` runs, or why its arguments won't do.
pub fn command(tool: &str, a: &ToolArgs) -> Result<Command, String> {
    let s = |k: &str| trimmed_arg(a, k);
    // Bodies keep their whitespace.
    let text = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_owned);
    let yes = |k: &str| a.get(k) == Some(&Value::Bool(true));
    let mut args: Vec<String> = Vec::new();
    fn flag(args: &mut Vec<String>, f: &str, v: Option<String>) {
        if let Some(v) = v {
            args.push(format!("--{f}={v}"));
        }
    }
    let target = |args: &mut Vec<String>, k: &str| -> Result<(), String> {
        let Some(v) = trimmed_arg(a, k) else {
            return Ok(());
        };
        if v.starts_with('-') {
            return Err(format!("bad {k}: {v}"));
        }
        args.push(v);
        Ok(())
    };
    let limit = |args: &mut Vec<String>| {
        if let Some(n) = a.get("limit").and_then(Value::as_number)
            && let Some(f) = n.as_f64()
            && f.fract() == 0.0
            && f >= 0.0
        {
            args.push(format!("--limit={}", js::number(n)));
        }
    };
    let gh = |args: Vec<String>, ok_codes: Vec<i32>| -> Result<Command, String> {
        Ok(Command {
            program: Program::Gh,
            args,
            ok_codes,
            repo: s("repo"),
        })
    };
    let push =
        |args: &mut Vec<String>, words: &[&str]| args.extend(words.iter().map(|w| (*w).to_owned()));
    match tool {
        "pr_create" => {
            push(&mut args, &["pr", "create"]);
            if let Some(t) = s("title") {
                flag(&mut args, "title", Some(t));
                flag(&mut args, "body", Some(text("body").unwrap_or_default()));
            } else if text("body").is_some() {
                return Err(
                    "give a title with the body, or neither to fill both from the commits".into(),
                );
            } else {
                args.push("--fill".into());
            }
            flag(&mut args, "base", s("base"));
            flag(&mut args, "head", s("head"));
            if yes("draft") {
                args.push("--draft".into());
            }
            gh(args, vec![0])
        }
        "pr_view" => {
            push(&mut args, &["pr", "view"]);
            target(&mut args, "pr")?;
            let mut fields = String::from(
                "number,title,state,isDraft,url,author,headRefName,baseRefName,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,body",
            );
            if yes("comments") {
                fields.push_str(",comments,reviews");
            }
            flag(&mut args, "json", Some(fields));
            gh(args, vec![0])
        }
        "pr_list" => {
            push(&mut args, &["pr", "list"]);
            for k in ["state", "head", "base", "author", "search"] {
                flag(&mut args, k, s(k));
            }
            limit(&mut args);
            flag(
                &mut args,
                "json",
                Some(
                    "number,title,state,isDraft,url,author,headRefName,baseRefName,updatedAt"
                        .into(),
                ),
            );
            gh(args, vec![0])
        }
        "pr_checks" => {
            push(&mut args, &["pr", "checks"]);
            target(&mut args, "pr")?;
            flag(
                &mut args,
                "json",
                Some("name,state,bucket,workflow,link,startedAt,completedAt".into()),
            );
            gh(args, vec![0, 8])
        }
        "pr_diff" => {
            push(&mut args, &["pr", "diff"]);
            target(&mut args, "pr")?;
            if yes("name_only") {
                args.push("--name-only".into());
            }
            gh(args, vec![0])
        }
        "pr_comment" | "issue_comment" => {
            let what = if tool == "pr_comment" { "pr" } else { "issue" };
            push(&mut args, &[what, "comment"]);
            target(&mut args, what)?;
            let Some(body) = text("body") else {
                return Err("body is required".into());
            };
            flag(&mut args, "body", Some(body));
            gh(args, vec![0])
        }
        "pr_edit" => {
            push(&mut args, &["pr", "edit"]);
            target(&mut args, "pr")?;
            let before = args.len();
            flag(&mut args, "title", s("title"));
            flag(&mut args, "body", text("body"));
            flag(&mut args, "base", s("base"));
            if args.len() == before {
                return Err("nothing to change: give a title, body or base".into());
            }
            gh(args, vec![0])
        }
        "pr_merge" => {
            // `--repo` keeps gh from cleaning up locally (switching branches, deleting the head branch and any
            // worktree it's checked out in), so `Gh::run` resolves the PR to its number and repository first.
            push(&mut args, &["pr", "merge"]);
            let (Some(number), Some(repo)) = (s("pr"), s("repo")) else {
                return Err("pr_merge needs the PR's number and repository".into());
            };
            if !digits(&number) {
                return Err("pr_merge needs the PR's number and repository".into());
            }
            args.push(number);
            flag(&mut args, "repo", Some(repo));
            match s("method").as_deref().unwrap_or("merge") {
                "merge" => args.push("--merge".into()),
                "squash" => args.push("--squash".into()),
                "rebase" => args.push("--rebase".into()),
                m => return Err(format!("unknown merge method {m}")),
            }
            if yes("auto") {
                args.push("--auto".into());
            }
            if yes("delete_branch") {
                args.push("--delete-branch".into());
            }
            gh(args, vec![0])
        }
        "issue_view" => {
            push(&mut args, &["issue", "view"]);
            target(&mut args, "issue")?;
            let mut fields =
                String::from("number,title,state,url,author,assignees,labels,createdAt,body");
            if yes("comments") {
                fields.push_str(",comments");
            }
            flag(&mut args, "json", Some(fields));
            gh(args, vec![0])
        }
        "issue_list" => {
            push(&mut args, &["issue", "list"]);
            for k in ["state", "label", "assignee", "search"] {
                flag(&mut args, k, s(k));
            }
            limit(&mut args);
            flag(
                &mut args,
                "json",
                Some("number,title,state,url,author,assignees,labels,updatedAt".into()),
            );
            gh(args, vec![0])
        }
        "issue_create" => {
            push(&mut args, &["issue", "create"]);
            let Some(title) = s("title") else {
                return Err("title is required".into());
            };
            flag(&mut args, "title", Some(title));
            flag(&mut args, "body", Some(text("body").unwrap_or_default()));
            if let Some(Value::Array(labels)) = a.get("labels") {
                for l in labels.iter().filter_map(Value::as_str) {
                    flag(&mut args, "label", Some(l.to_owned()));
                }
            }
            gh(args, vec![0])
        }
        "run_list" => {
            push(&mut args, &["run", "list"]);
            flag(&mut args, "branch", s("branch"));
            flag(&mut args, "workflow", s("workflow"));
            limit(&mut args);
            flag(
                &mut args,
                "json",
                Some("databaseId,workflowName,displayTitle,headBranch,event,status,conclusion,url,createdAt".into()),
            );
            gh(args, vec![0])
        }
        "run_view" => {
            push(&mut args, &["run", "view"]);
            let Some(id) = s("run_id") else {
                return Err("run_id is required".into());
            };
            if !digits(&id) {
                return Err(format!("bad run_id: {id}"));
            }
            args.push(id);
            if yes("log_failed") {
                args.push("--log-failed".into());
            }
            gh(args, vec![0])
        }
        "api" => {
            args.push("api".into());
            let Some(endpoint) = s("endpoint") else {
                return Err("endpoint is required".into());
            };
            if endpoint.starts_with('-') {
                return Err(format!("bad endpoint: {endpoint}"));
            }
            args.push(endpoint);
            flag(&mut args, "method", s("method"));
            if let Some(Value::Object(fields)) = a.get("fields") {
                // `toSorted` by UTF-16 code units: the keys' default order.
                let mut entries: Vec<(&String, &Value)> = fields.iter().collect();
                entries.sort_by(|(x, _), (y, _)| x.encode_utf16().cmp(y.encode_utf16()));
                for (k, v) in entries {
                    match v {
                        Value::String(v) => {
                            args.push("--raw-field".into());
                            args.push(format!("{k}={v}"));
                        }
                        // -F reads `@file` values from disk; JSON scalars never start with `@`.
                        Value::Number(n) => {
                            args.push("--field".into());
                            args.push(format!("{k}={}", js::number(n)));
                        }
                        Value::Bool(b) => {
                            args.push("--field".into());
                            args.push(format!("{k}={b}"));
                        }
                        Value::Null => {
                            args.push("--field".into());
                            args.push(format!("{k}=null"));
                        }
                        _ => {
                            return Err(format!(
                                "field {k}: only strings, numbers, booleans and null (use graphql variables or a string for more)"
                            ));
                        }
                    }
                }
            }
            flag(&mut args, "jq", s("jq"));
            if yes("paginate") {
                args.push("--paginate".into());
            }
            gh(args, vec![0])
        }
        "gh" => {
            let Some(Value::Array(list)) = a.get("args") else {
                return Err("args must be a list of strings".into());
            };
            for v in list {
                let Some(v) = v.as_str() else {
                    return Err("args must be a list of strings".into());
                };
                args.push(v.to_owned());
            }
            if args.is_empty() {
                return Err("args is empty".into());
            }
            if let Some(refused) = huntaway_shared::gh::refuse(&args) {
                return Err(refused);
            }
            gh(args, vec![0])
        }
        "git_push" => {
            args.push("push".into());
            if yes("force_with_lease") {
                args.push("--force-with-lease".into());
            }
            let remote = s("remote").unwrap_or_else(|| "origin".into());
            let branch = s("branch").unwrap_or_else(|| "HEAD".into());
            if remote.starts_with('-') || branch.starts_with('-') {
                return Err("bad remote or branch".into());
            }
            // A branch name, not a refspec: `+HEAD:refs/heads/master` would force-push master.
            if !branch_name(&branch) {
                return Err("branch must be a branch name".into());
            }
            // HEAD pushes the current branch under its own name, and -u makes it the upstream.
            args.push("-u".into());
            args.push(remote);
            args.push(branch);
            Ok(Command {
                program: Program::Git,
                args,
                ok_codes: vec![0],
                repo: None,
            })
        }
        _ => Err(format!("unknown tool {tool}")),
    }
}

/// Whether git_push's `branch` is a branch name git would take (`git check-ref-format --branch`) rather than a
/// refspec: a leading `+` forces the push and a `:` names another ref to push to. A `+` further in is part of the name
/// (`feature/c++`).
pub fn branch_name(branch: &str) -> bool {
    let Some(first) = branch.chars().next() else {
        return false;
    };
    !"-+/".contains(first)
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && branch != "@"
        && !["..", "//", "@{"].iter().any(|x| branch.contains(x))
        && !has_ref_chars(branch)
        && branch
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// Whether `s` has whitespace, control characters (C0, DEL and C1), or characters git takes for something else in a
/// ref (JavaScript's `\s` is its whitespace).
fn has_ref_chars(s: &str) -> bool {
    s.chars().any(|c| {
        let n = c as u32;
        n <= 0x1f || (0x7f..=0x9f).contains(&n) || js::js_ws(c) || ":^~*?[\\".contains(c)
    })
}

/// A PR's number and `[HOST/]OWNER/REPO`, from its URL.
pub fn pr_from_url(url: &str) -> Option<(String, String)> {
    let t = js::js_trim(url);
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() != 5 || parts[3] != "pull" {
        return None;
    }
    let (host, owner, name, number) = (parts[0], parts[1], parts[2], parts[4]);
    if number.is_empty() || !digits(number) {
        return None;
    }
    let repo = if host == "github.com" {
        format!("{owner}/{name}")
    } else {
        format!("{host}/{owner}/{name}")
    };
    Some((number.to_owned(), repo))
}

fn mentions_merge(call: &str) -> bool {
    call.to_lowercase().contains("merge")
}

/// Whether call `a` to `tool` may merge a pull request: pr_merge, `gh pr merge`, or GitHub's API (REST or GraphQL)
/// with "merge" anywhere in the call, or with a request read from a file, which can't be seen. It errs on the side of
/// asking the board: a call that only reads (a PR's mergeability, say) is refused too while a merge waits for
/// approval. `json` is the call's arguments as JSON.
pub fn merges(tool: &str, a: &ToolArgs, json: &str) -> bool {
    match tool {
        "pr_merge" => true,
        // Wherever its words are: flags (and their values) can come between a command and its subcommand
        // (`pr --repo o/r merge`), so any call with both words counts.
        "gh" => {
            let args: Vec<&str> = match a.get("args") {
                Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            };
            let has = |w: &str| args.iter().any(|x| x.to_lowercase() == w);
            // `--input FILE` (or `-`) is the request body, and `-F key=@FILE` a field's value.
            let from_file = args
                .iter()
                .any(|x| x.starts_with("--input") || x.starts_with('@') || x.contains("=@"));
            (has("pr") && has("merge"))
                || (has("api") && (from_file || mentions_merge(&args.join(" "))))
        }
        // Its string fields are sent as they are (--raw-field), never read from files.
        "api" => mentions_merge(json),
        _ => false,
    }
}

/// Output beyond this (in bytes) is cut from the middle.
pub const MAX_OUTPUT: usize = 60_000;

/// Keep the start and end of long output (a log's failure is usually at the end).
pub fn clip(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() <= MAX_OUTPUT {
        return s.to_owned();
    }
    // Back up to a char boundary.
    let floor = |start: usize| {
        let mut i = start;
        while i > 0 && !s.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let head = floor(MAX_OUTPUT / 2);
    let tail = floor(b.len() - MAX_OUTPUT / 2);
    format!(
        "{}\n\n[… {} bytes cut …]\n\n{}",
        &s[..head],
        tail - head,
        &s[tail..]
    )
}

/// A process's end as Rust's `ExitStatus` shows it (`exit status: 1`, `signal: 9 (SIGKILL)`).
pub fn exit_status(code: Option<i32>, signal: Option<&str>) -> String {
    if let Some(code) = code {
        return format!("exit status: {code}");
    }
    let number = match signal.unwrap_or("") {
        "SIGHUP" => 1,
        "SIGINT" => 2,
        "SIGQUIT" => 3,
        "SIGABRT" => 6,
        "SIGKILL" => 9,
        "SIGSEGV" => 11,
        "SIGPIPE" => 13,
        "SIGTERM" => 15,
        _ => 0,
    };
    format!("signal: {number} ({})", signal.unwrap_or("unknown"))
}

/// A signal's name as Node gives it, from its number.
pub fn signal_name(n: i32) -> String {
    match n {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        3 => "SIGQUIT".into(),
        6 => "SIGABRT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        _ => format!("SIG{n}"),
    }
}

// apps/server/src/github/gh/commands.test.ts.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> ToolArgs {
        match v {
            Value::Object(o) => o,
            _ => unreachable!(),
        }
    }
    fn built(tool: &str, a: Value) -> Command {
        command(tool, &obj(a)).unwrap_or_else(|e| panic!("{tool} {e}"))
    }
    fn args(tool: &str, a: Value) -> Vec<String> {
        built(tool, a).args
    }
    fn refused(tool: &str, a: Value) -> bool {
        command(tool, &obj(a)).is_err()
    }
    fn gh(a: &[&str]) -> bool {
        merges("gh", &obj(json!({ "args": a })), "")
    }
    fn api_merges(a: Value, json: &str) -> bool {
        merges("api", &obj(a), json)
    }

    #[test]
    fn builds_every_tools_command() {
        let full = json!({ "pr": "3", "repo": "o/r", "issue": "4", "body": "b", "title": "t", "run_id": "5", "endpoint": "user", "args": ["status"] });
        for tool in [
            "pr_create",
            "pr_view",
            "pr_list",
            "pr_checks",
            "pr_diff",
            "pr_comment",
            "pr_edit",
            "pr_merge",
            "issue_view",
            "issue_list",
            "issue_create",
            "issue_comment",
            "run_list",
            "run_view",
            "api",
            "gh",
            "git_push",
        ] {
            assert!(!refused(tool, full.clone()), "{tool}");
        }
        assert!(refused("no_such_tool", full));
    }

    #[test]
    fn builds_commands_with_flag_values_and_no_target_starting_with_a_dash() {
        assert_eq!(args("pr_create", json!({})), ["pr", "create", "--fill"]);
        let create = built(
            "pr_create",
            json!({ "title": "Fix it", "body": "- one\n", "base": "master", "draft": true, "repo": "o/r" }),
        );
        assert_eq!(
            create.args,
            [
                "pr",
                "create",
                "--title=Fix it",
                "--body=- one\n",
                "--base=master",
                "--draft"
            ]
        );
        assert_eq!(create.repo.as_deref(), Some("o/r"));
        let api = built(
            "api",
            json!({ "endpoint": "repos/{owner}/{repo}/pulls", "repo": "cli/cli" }),
        );
        assert_eq!(api.args, ["api", "repos/{owner}/{repo}/pulls"]);
        assert_eq!(api.repo.as_deref(), Some("cli/cli"));
        assert!(refused("pr_create", json!({ "body": "x" })));
        assert_eq!(
            args(
                "pr_merge",
                json!({ "pr": "12", "repo": "o/r", "delete_branch": true })
            ),
            [
                "pr",
                "merge",
                "12",
                "--repo=o/r",
                "--merge",
                "--delete-branch"
            ]
        );
        assert!(refused("pr_merge", json!({ "pr": "12" })));
        assert!(refused(
            "pr_merge",
            json!({ "pr": "feature", "repo": "o/r" })
        ));
        assert!(refused("pr_edit", json!({ "pr": "1" })));
        assert_eq!(
            args("pr_edit", json!({ "body": "" })),
            ["pr", "edit", "--body="]
        );
        assert_eq!(
            args("pr_edit", json!({ "pr": "1", "title": "T" })),
            ["pr", "edit", "1", "--title=T"]
        );
        assert!(refused(
            "pr_view",
            json!({ "pr": "-R evil.example.com/o/r" })
        ));
        assert_eq!(built("pr_checks", json!({})).ok_codes, [0, 8]);
        assert_eq!(
            args(
                "api",
                json!({ "endpoint": "repos/{owner}/{repo}/issues", "fields": { "title": "@x" }, "paginate": true })
            ),
            [
                "api",
                "repos/{owner}/{repo}/issues",
                "--raw-field",
                "title=@x",
                "--paginate"
            ]
        );
        assert_eq!(
            args(
                "api",
                json!({ "endpoint": "graphql", "fields": { "n": 2, "b": true, "z": null } })
            ),
            [
                "api", "graphql", "--field", "b=true", "--field", "n=2", "--field", "z=null"
            ]
        );
        assert!(refused(
            "api",
            json!({ "endpoint": "x", "fields": { "a": [1] } })
        ));
        assert!(refused("run_view", json!({ "run_id": "1; rm" })));
        assert!(refused("gh", json!({ "args": [] })));
        assert!(refused("gh", json!({ "args": ["auth", "token"] })));
        assert_eq!(
            args(
                "issue_create",
                json!({ "title": "T", "labels": ["a", "b"] })
            ),
            [
                "issue",
                "create",
                "--title=T",
                "--body=",
                "--label=a",
                "--label=b"
            ]
        );
        let push = built("git_push", json!({ "repo": "ignored" }));
        assert_eq!(push.program, Program::Git);
        assert_eq!(push.args, ["push", "-u", "origin", "HEAD"]);
        assert_eq!(
            args("git_push", json!({ "branch": "ia/x-1_fix.it" })),
            ["push", "-u", "origin", "ia/x-1_fix.it"]
        );
        assert_eq!(
            args("pr_list", json!({ "limit": 5.0 })),
            [
                "pr",
                "list",
                "--limit=5",
                "--json=number,title,state,isDraft,url,author,headRefName,baseRefName,updatedAt"
            ]
        );
    }

    #[test]
    fn pushes_a_branch_not_a_refspec() {
        for bad in [
            "+HEAD:refs/heads/master",
            "HEAD:master",
            ":master",
            "-f",
            "a b",
            "a..b",
            "x^",
            "*",
            "+master",
            "a[b",
            "@",
            "a@{1}",
            "a/.b",
            "a.lock",
            "a/",
            "a.",
            "a//b",
            "a\tb",
            "a\u{85}b",
        ] {
            assert!(refused("git_push", json!({ "branch": bad })), "{bad}");
        }
        for good in ["feature/c++", "HEAD", "v1.2", "a@b", "x+"] {
            assert_eq!(
                args("git_push", json!({ "branch": good })),
                ["push", "-u", "origin", good]
            );
        }
        assert!(!branch_name(""));
    }

    #[test]
    fn knows_which_calls_merge() {
        assert!(merges("pr_merge", &obj(json!({ "pr": "1" })), ""));
        assert!(gh(&["pr", "merge", "1", "--squash"]) && gh(&["--help", "pr", "merge"]));
        assert!(
            gh(&["pr", "--repo=o/r", "merge", "1", "--merge"])
                && gh(&["pr", "-R", "o/r", "merge", "1"])
        );
        assert!(gh(&["api", "--method", "PUT", "repos/o/r/pulls/1/merge"]));
        assert!(gh(&["api", "-X", "PUT", "repos/o/r/pulls/1/merge"]));
        assert!(gh(&[
            "api",
            "graphql",
            "-f",
            "query=mutation { mergePullRequest(input: {}) { clientMutationId } }"
        ]));
        assert!(api_merges(
            json!({ "endpoint": "repos/o/r/pulls/1/merge", "method": "PUT" }),
            r#"{"endpoint":"repos/o/r/pulls/1/merge","method":"PUT"}"#
        ));
        assert!(api_merges(
            json!({}),
            r#"{"endpoint":"graphql","fields":{"query":"mutation { enablePullRequestAutoMerge(input: {}) { clientMutationId } }"}}"#
        ));
        assert!(
            gh(&[
                "api",
                "graphql",
                "--method",
                "POST",
                "--input",
                "/x/payload.json"
            ]) && gh(&["api", "graphql", "--input=/x/p.json"])
        );
        assert!(
            gh(&["api", "graphql", "-F", "query=@/x/query.graphql"])
                && gh(&["api", "graphql", "--field=query=@q"])
        );
        assert!(api_merges(
            json!({}),
            r#"{"endpoint":"repos/o/r/pulls/1/merge"}"#
        ));
        assert!(
            !gh(&["api", "repos/o/r/pulls/1"])
                && !gh(&[
                    "api",
                    "graphql",
                    "-f",
                    "query={ viewer { login } }",
                    "-F",
                    "n=1"
                ])
        );
        assert!(!api_merges(
            json!({}),
            r#"{"endpoint":"repos/o/r/issues","fields":{"body":"@someone"}}"#
        ));
        assert!(
            !gh(&["pr", "view", "1"])
                && !merges("pr_view", &obj(json!({ "pr": "1" })), "")
                && !merges("pr_checks", &obj(json!({ "pr": "merge" })), "")
        );
    }

    #[test]
    fn reads_pull_requests_urls() {
        assert_eq!(
            pr_from_url("https://github.com/o/r/pull/12\n"),
            Some(("12".into(), "o/r".into()))
        );
        assert_eq!(
            pr_from_url("https://ghe.example.com/o/r/pull/3"),
            Some(("3".into(), "ghe.example.com/o/r".into()))
        );
        assert_eq!(pr_from_url("https://github.com/o/r/issues/3"), None);
        assert_eq!(pr_from_url("no pull request"), None);
    }

    #[test]
    fn clips_long_output_from_the_middle_on_a_characters_boundary() {
        assert_eq!(clip("short"), "short");
        let long = "é".repeat(MAX_OUTPUT);
        let c = clip(&long);
        assert!(c.len() < long.len() && c.contains("bytes cut"));
        assert!(!c.contains('\u{fffd}'));
        assert_eq!(exit_status(Some(1), None), "exit status: 1");
        assert_eq!(exit_status(None, Some("SIGKILL")), "signal: 9 (SIGKILL)");
    }
}
