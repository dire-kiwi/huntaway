//! The Rust github area against the TypeScript one, live (tests/golden/github.ts runs apps/server/src/github under
//! node): the pure parts asked the same questions, and `Gh` given the same operations over two copies of one fake
//! GitHub, each behind a recorder that logs every gh call's arguments and its GitHub and git variables. The answers,
//! the recorded calls and the fakes' states after must be the same (temp folders and config folders' ids masked).
//! What goes to the agent (a tool call's text, news) is compared as text.
//!
//! Skipped, saying so, where node or the workspace's `node_modules` (`pnpm install`) isn't there.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use huntaway_git::Git;
use huntaway_git::github::commands::{Program, clip, command, merges, pr_from_url};
use huntaway_git::github::gh::{Gh, GhCallOptions, GhConfig, GhRun};
use huntaway_git::github::js;
use huntaway_git::github::pr_watch::failed::{board_checks, log_tail, told_failures};
use huntaway_git::github::pr_watch::merged::{states_of, states_query};
use huntaway_git::github::pr_watch::pr::{
    Check, CheckState, Pr, Remark, Seen, compare, next_threads, note, parse_pr, summary,
    unreadable, with_threads,
};
use huntaway_git::github::pr_watch::seen::WatchRow;
use huntaway_git::github::pr_watch::target::{Target, parse_target, preview_for, target_of_url};
use huntaway_git::github::pull_requests::approved_by_reviews;
use huntaway_shared::gh::parse_account;
use serde_json::{Map, Value, json};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The TypeScript's answers to `input`, or None when it can't be run here.
fn typescript(input: &Value) -> Option<Vec<Value>> {
    let root = root();
    if !root.join("apps/server/node_modules/effect").exists() {
        eprintln!("skipped: no apps/server/node_modules (pnpm install)");
        return None;
    }
    let mut child = match Command::new("node")
        .arg(root.join("rust/git/tests/golden/github.ts"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("skipped: node can't be run ({e})");
            return None;
        }
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "the TypeScript failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(serde_json::from_slice(&out.stdout).expect("JSON from the TypeScript"))
}

// ---- the pure parts as the TypeScript's values --------------------------------------------------------------------

fn check_json(c: &Check) -> Value {
    let state = match c.state {
        CheckState::Pending => "Pending",
        CheckState::Passed => "Passed",
        CheckState::Failed => "Failed",
    };
    json!({ "key": c.key, "name": c.name, "state": state, "conclusion": c.conclusion, "url": c.url, "required": c.required, "job": c.job })
}

fn remark_json(r: &Remark) -> Value {
    json!({ "id": r.id, "author": r.author, "bot": r.bot, "association": r.association, "kind": r.kind.as_str(),
        "review_state": r.review_state, "path": r.path, "line": r.line, "body": r.body, "url": r.url, "at": r.at })
}

fn pr_json(pr: &Pr) -> Value {
    json!({ "viewer": pr.viewer, "url": pr.url, "number": pr.number, "title": pr.title, "state": pr.state, "draft": pr.draft,
        "base": pr.base, "head": pr.head, "mergeable": pr.mergeable, "merge_state": pr.merge_state,
        "review_decision": pr.review_decision, "checks": pr.checks.iter().map(check_json).collect::<Vec<_>>(),
        "remarks": pr.remarks.iter().map(remark_json).collect::<Vec<_>>() })
}

fn target_json(t: &Target) -> Value {
    json!({ "host": t.host, "owner": t.owner, "name": t.name, "number": t.number })
}

fn result<A>(r: Result<A, String>, ok: impl FnOnce(A) -> Value) -> Value {
    match r {
        Ok(a) => json!({ "ok": ok(a) }),
        Err(e) => json!({ "err": e }),
    }
}

fn obj(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Rust's answer to a pure question.
fn rust_pure(q: &Value) -> Value {
    let parsed = || parse_pr(&q["answer"]);
    match q["fn"].as_str().unwrap() {
        "command" => result(
            command(q["tool"].as_str().unwrap(), &obj(&q["args"])),
            |c| json!({ "program": if c.program == Program::Gh { "gh" } else { "git" }, "args": c.args, "okCodes": c.ok_codes, "repo": c.repo }),
        ),
        "merges" => json!(merges(
            q["tool"].as_str().unwrap(),
            &obj(&q["args"]),
            &js::stringify(&q["args"])
        )),
        "prFromUrl" => match pr_from_url(q["url"].as_str().unwrap()) {
            Some((n, r)) => json!([n, r]),
            None => Value::Null,
        },
        "clip" => json!(clip(q["text"].as_str().unwrap())),
        "parseTarget" => {
            let def = q["def"].as_array().map(|d| {
                (
                    d[0].as_str().unwrap().to_owned(),
                    d[1].as_str().unwrap().to_owned(),
                )
            });
            result(
                parse_target(
                    q["given"].as_str().unwrap(),
                    def.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
                ),
                |t| {
                    let mut v = target_json(&t);
                    v["key"] = json!(t.key());
                    v["label"] = json!(t.label());
                    v
                },
            )
        }
        "targetOfUrl" => target_of_url(q["url"].as_str())
            .map(|t| target_json(&t))
            .unwrap_or(Value::Null),
        "previewFor" => json!(preview_for(q["template"].as_str(), q["url"].as_str())),
        "parsePr" => result(parsed(), |p| pr_json(&p)),
        "summary" => parsed().map(|p| summary(&p)).unwrap_or(Value::Null),
        "compare" => match parsed() {
            Err(_) => Value::Null,
            Ok(pr) => {
                let seen: Option<Seen> = serde_json::from_value(q["seen"].clone()).ok();
                let c = compare(
                    seen.as_ref(),
                    &pr,
                    &strs(&q["events"]),
                    q["waiting"] == json!(true),
                );
                json!({ "quiet": c.quiet, "news": c.news.map(|n| json!({ "news": n.news, "told": n.told })) })
            }
        },
        "toldFailures" => match parsed() {
            Err(_) => Value::Null,
            Ok(pr) => {
                let row: Option<WatchRow> = serde_json::from_value(q["row"].clone()).ok();
                serde_json::to_value(told_failures(row.as_ref(), &pr)).unwrap()
            }
        },
        "boardChecks" => match parsed() {
            Err(_) => Value::Null,
            Ok(pr) => serde_json::to_value(board_checks(
                q["url"].as_str().unwrap(),
                &pr.head,
                &pr.checks,
                q["now"].as_str().unwrap(),
            ))
            .unwrap(),
        },
        "withThreads" => json!({
            "next": next_threads(&q["answer"]),
            "merged": result(with_threads(&q["answer"], &q["page"]), |v| v),
        }),
        "logTail" => json!(log_tail(q["raw"].as_str().unwrap())),
        "statesQuery" => {
            let targets: Vec<Target> = q["targets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| Target {
                    host: t["host"].as_str().unwrap().into(),
                    owner: t["owner"].as_str().unwrap().into(),
                    name: t["name"].as_str().unwrap().into(),
                    number: t["number"].as_i64().unwrap(),
                })
                .collect();
            let s = states_query(&targets);
            json!({ "query": s.query, "vars": s.vars, "numbers": s.numbers })
        }
        "statesOf" => result(
            states_of(&q["answer"], q["n"].as_u64().unwrap() as usize),
            |all| {
                Value::Array(
                all.iter()
                    .map(|r| match r {
                        None => Value::Null,
                        Some(r) => json!({ "state": r.state, "head": r.head, "checks": r.checks.iter().map(check_json).collect::<Vec<_>>() }),
                    })
                    .collect(),
            )
            },
        ),
        "approvedByReviews" => json!(approved_by_reviews(&q["pr"])),
        "unreadable" => unreadable(
            q["label"].as_str().unwrap(),
            q["number"].as_i64().unwrap(),
            q["url"].as_str().unwrap(),
            q["times"].as_u64().unwrap() as usize,
            q["error"].as_str().unwrap(),
        ),
        "note" => json!(note(&q["news"])),
        other => panic!("unknown question {other}"),
    }
}

// ---- answers from GitHub, as tests' fixtures ----------------------------------------------------------------------

fn author(login: &str, bot: bool) -> Value {
    json!({ "__typename": if bot { "Bot" } else { "User" }, "login": login })
}

/// A `QUERY` answer for a pull request with these checks, comments, reviews and review threads.
fn answer(
    state: &str,
    mergeable: &str,
    head: &str,
    contexts: Value,
    comments: Value,
    reviews: Value,
    threads: Value,
) -> Value {
    json!({ "data": { "viewer": { "login": "me" }, "repository": { "pullRequest": {
        "url": "https://github.com/o/r/pull/7", "number": 7, "title": "Fix it", "state": state, "isDraft": false,
        "baseRefName": "main", "headRefOid": head, "mergeable": mergeable, "mergeStateStatus": "CLEAN", "reviewDecision": null,
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "contexts": { "nodes": contexts } } } }] },
        "comments": { "nodes": comments }, "reviews": { "nodes": reviews },
        "reviewThreads": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": threads },
    } } } })
}

fn run_check(
    id: Value,
    name: &str,
    status: &str,
    conclusion: Value,
    required: bool,
    suite: Value,
) -> Value {
    json!({ "__typename": "CheckRun", "databaseId": id, "name": name, "status": status, "conclusion": conclusion,
        "detailsUrl": format!("https://ci/{name}"), "isRequired": required, "checkSuite": suite })
}

fn suite(id: Value, status: &str, workflow: &str) -> Value {
    json!({ "databaseId": id, "status": status, "workflowRun": { "workflow": { "name": workflow } } })
}

fn comment(id: &str, who: &str, assoc: &str, body: &str, at: Value) -> Value {
    json!({ "id": id, "author": author(who, who.ends_with("[bot]")), "authorAssociation": assoc, "body": body, "url": format!("https://c/{id}"), "createdAt": at })
}

fn answers() -> Vec<Value> {
    let contexts = json!([
        run_check(json!(11), "lint", "COMPLETED", json!("FAILURE"), true, suite(json!(1), "COMPLETED", "ci")),
        run_check(json!(12), "test", "COMPLETED", json!("SUCCESS"), true, suite(json!(1), "COMPLETED", "ci")),
        run_check(json!(13), "skip", "COMPLETED", json!("SKIPPED"), false, suite(json!("2"), "IN_PROGRESS", "deploy")),
        run_check(json!("x9"), "odd", "QUEUED", Value::Null, false, Value::Null),
        { "__typename": "StatusContext", "context": "ext", "state": "ERROR", "targetUrl": null, "createdAt": "2026-01-01T00:00:00Z", "isRequired": false },
        { "__typename": "StatusContext", "context": "pend", "state": "PENDING", "targetUrl": "https://s", "createdAt": null, "isRequired": true },
        { "__typename": "Other" },
    ]);
    let long = format!("<!-- meta -->{}<!-- open", "é".repeat(900));
    let comments = json!([
        comment("c1", "someone", "MEMBER", "first", json!("2026-11-01T00:00:02Z")),
        comment("c2", "me", "OWNER", "mine", json!("2026-11-01T00:00:01Z")),
        comment("c3", "renovate[bot]", "NONE", &long, Value::Null),
        { "id": "c4", "author": null, "authorAssociation": "NONE", "body": "ghost", "url": null, "createdAt": "2026-11-01T00:00:03Z" },
        { "author": author("x", false), "body": "no id" },
    ]);
    let reviews = json!([
        { "id": "r1", "author": author("rev", false), "authorAssociation": "COLLABORATOR", "state": "CHANGES_REQUESTED", "body": "fix", "url": "https://r/1", "submittedAt": "2026-11-01T00:00:04Z" },
        { "id": "r2", "author": author("rev", false), "authorAssociation": "COLLABORATOR", "state": "COMMENTED", "body": "  ", "url": "https://r/2", "submittedAt": "2026-11-01T00:00:05Z" },
        { "id": "r3", "author": author("rev", false), "state": "PENDING", "body": "draft" },
    ]);
    let threads = json!([
        { "path": "a.rs", "comments": { "nodes": [
            { "id": "t1", "author": author("rev", false), "authorAssociation": "COLLABORATOR", "body": "here", "url": "https://t/1", "createdAt": "2026-11-01T00:00:06Z", "path": null, "line": null, "originalLine": 12 },
            { "id": "t2", "author": author("rev", false), "authorAssociation": "COLLABORATOR", "body": "and", "url": "https://t/2", "createdAt": "2026-11-01T00:00:07Z", "path": "b.rs", "line": 3.0, "originalLine": 1 },
        ] } },
    ]);
    let many: Vec<Value> = (0..25)
        .map(|i| {
            comment(
                &format!("m{i}"),
                "someone",
                "CONTRIBUTOR",
                &format!("c{i}"),
                json!(format!("2026-11-02T00:00:{i:02}Z")),
            )
        })
        .collect();
    vec![
        answer(
            "OPEN",
            "MERGEABLE",
            "h1",
            contexts.clone(),
            comments.clone(),
            reviews.clone(),
            threads.clone(),
        ),
        answer(
            "OPEN",
            "CONFLICTING",
            "h2",
            json!([run_check(
                json!(21),
                "build",
                "IN_PROGRESS",
                Value::Null,
                false,
                suite(json!(3), "IN_PROGRESS", "ci")
            )]),
            json!([]),
            json!([]),
            json!([]),
        ),
        answer(
            "OPEN",
            "CONFLICTING",
            "h3",
            json!([]),
            json!([]),
            json!([]),
            json!([]),
        ),
        answer(
            "MERGED",
            "UNKNOWN",
            "h4",
            json!([run_check(
                json!(31),
                "ok",
                "COMPLETED",
                json!("SUCCESS"),
                false,
                suite(json!(4), "COMPLETED", "ci")
            )]),
            json!([]),
            json!([]),
            json!([]),
        ),
        answer(
            "OPEN",
            "MERGEABLE",
            "h5",
            json!([run_check(
                json!(41),
                "first",
                "COMPLETED",
                json!("SUCCESS"),
                false,
                suite(json!(5), "IN_PROGRESS", "ci")
            )]),
            Value::Array(many),
            json!([]),
            json!([]),
        ),
        json!({ "errors": [{ "message": "Could not resolve to a PullRequest" }, { "message": "and more" }] }),
        json!({ "data": { "repository": { "pullRequest": null } } }),
        json!("not an object"),
    ]
}

fn pure_questions() -> Vec<Value> {
    let mut q = vec![];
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
        "nope",
    ] {
        q.push(json!({ "fn": "command", "tool": tool, "args": full }));
        q.push(json!({ "fn": "command", "tool": tool, "args": {} }));
    }
    for (tool, args) in [
        (
            "pr_list",
            json!({ "state": "all", "limit": 5, "author": "@me", "search": " x " }),
        ),
        (
            "api",
            json!({ "endpoint": "graphql", "fields": { "z": null, "n": 1.5, "a": "s", "B": true, "é": 1e21 }, "jq": ".x", "paginate": true, "method": "POST" }),
        ),
        ("api", json!({ "endpoint": "-x" })),
        ("gh", json!({ "args": ["auth", "token"] })),
        ("gh", json!({ "args": ["pr", 1] })),
        (
            "pr_merge",
            json!({ "pr": "12", "repo": "o/r", "method": "rebase", "auto": true }),
        ),
        (
            "pr_merge",
            json!({ "pr": "12", "repo": "o/r", "method": "fast" }),
        ),
        (
            "git_push",
            json!({ "branch": "feature/c++", "remote": "up", "force_with_lease": true }),
        ),
        ("git_push", json!({ "branch": "a\u{85}b" })),
        (
            "issue_create",
            json!({ "title": "T", "labels": ["a", 1, "b"] }),
        ),
        (
            "pr_create",
            json!({ "title": " T ", "head": "h", "draft": false }),
        ),
    ] {
        q.push(json!({ "fn": "command", "tool": tool, "args": args }));
    }
    for (tool, args) in [
        ("gh", json!({ "args": ["pr", "--repo=o/r", "merge", "1"] })),
        ("gh", json!({ "args": ["api", "-F", "q=@f"] })),
        ("gh", json!({ "args": ["api", "repos/o/r/pulls/1"] })),
        ("api", json!({ "endpoint": "repos/o/r/pulls/1/MERGE" })),
        (
            "api",
            json!({ "endpoint": "x", "fields": { "1": "merge" } }),
        ),
        ("pr_view", json!({ "pr": "merge" })),
    ] {
        q.push(json!({ "fn": "merges", "tool": tool, "args": args }));
    }
    for url in [
        "https://github.com/o/r/pull/12\n",
        "http://ghe.x/o/r/pull/3",
        "https://github.com/o/r/pull/",
        "x",
    ] {
        q.push(json!({ "fn": "prFromUrl", "url": url }));
    }
    q.push(json!({ "fn": "clip", "text": "é".repeat(40_000) }));
    q.push(json!({ "fn": "clip", "text": "short" }));
    for (given, def) in [
        ("12", json!(["github.com", "o/r"])),
        ("#12", json!(["ghe.example.com", "o/r"])),
        ("+7.00", json!(["github.com", "o/r"])),
        ("7.5", json!(["github.com", "o/r"])),
        ("0", json!(["github.com", "o/r"])),
        ("12", Value::Null),
        ("a/b#3", Value::Null),
        ("a/b#3", json!(["GHE.x", "o/r"])),
        ("a b/c#3", Value::Null),
        ("https://www.github.com/O/R/pull/9/files#x", Value::Null),
        ("https://GHE.example.com/o/r/pull/9?x=1", Value::Null),
        ("https://github.com/o/r/issues/9", Value::Null),
        ("https://github.com/o/r!/pull/9", Value::Null),
        ("nonsense", Value::Null),
        ("  #12  ", json!(["github.com", "o/r.git-x"])),
    ] {
        q.push(json!({ "fn": "parseTarget", "given": given, "def": def }));
    }
    for url in ["https://github.com/o/r/pull/4", "nope"] {
        q.push(json!({ "fn": "targetOfUrl", "url": url }));
        q.push(json!({ "fn": "previewFor", "template": "https://pr-{pr}.x/{pr}", "url": url }));
    }
    q.push(json!({ "fn": "previewFor", "template": null, "url": "https://github.com/o/r/pull/4" }));
    let events = json!(["checks_failed", "checks_passed", "comments", "conflicts"]);
    let seen_some = json!({ "head": "h1", "failed": ["run:11"], "passed": false, "remarks": ["c1"], "conflicting": true });
    for a in answers() {
        q.push(json!({ "fn": "parsePr", "answer": a }));
        q.push(json!({ "fn": "summary", "answer": a }));
        for seen in [
            Value::Null,
            json!({ "head": null, "failed": [], "passed": false, "remarks": [], "conflicting": false }),
            seen_some.clone(),
        ] {
            for (ev, waiting) in [
                (events.clone(), true),
                (json!(["checks_failed", "checks_passed"]), true),
                (json!(["comments"]), false),
            ] {
                q.push(json!({ "fn": "compare", "answer": a, "seen": seen, "events": ev, "waiting": waiting }));
            }
        }
        for row in [
            Value::Null,
            json!({ "seen": seen_some, "pending": { "call_id": "in_review:x", "told": seen_some }, "last": null, "polled_at": "", "comment_wakes": 0, "comments_paused": false }),
        ] {
            q.push(json!({ "fn": "toldFailures", "answer": a, "row": row }));
        }
        q.push(json!({ "fn": "boardChecks", "answer": a, "url": "https://github.com/o/r/pull/7", "now": "2026-11-30T00:00:00.000Z" }));
    }
    let first = json!({ "data": { "repository": { "pullRequest": { "number": 7, "reviewThreads": { "pageInfo": { "hasNextPage": true, "endCursor": "c1" }, "nodes": [{ "path": "a" }] } } } } });
    for page in [
        json!({ "data": { "repository": { "pullRequest": { "reviewThreads": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [{ "path": "b" }] } } } } }),
        json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {} } } } }),
        json!({ "errors": [{ "message": "boom" }] }),
    ] {
        q.push(json!({ "fn": "withThreads", "answer": first, "page": page }));
    }
    for raw in [
        "build\tSet up\t2026-11-01T01:02:03.4567890Z \u{feff}##[group]Run x\nbuild\tSet up\t2026-11-01T01:02:03.4567890Z \u{1b}[31merror\u{1b}[0m: bad\r\nbuild\tSet up\t2026-11-01T01:02:03.4567890Z ##[endgroup]\nbuild\tTest\tno time here\nplain line\n\n\n".to_owned(),
        (0..120).map(|i| format!("j\ts{}\t2026-11-01T01:02:03.4567890Z line {i} {}\n", i / 40, "x".repeat(if i == 100 { 500 } else { 60 }))).collect::<String>(),
        String::new(),
    ] {
        q.push(json!({ "fn": "logTail", "raw": raw }));
    }
    let targets = json!([{ "host": "github.com", "owner": "o", "name": "r", "number": 1 }, { "host": "github.com", "owner": "a", "name": "b", "number": 22 }]);
    q.push(json!({ "fn": "statesQuery", "targets": targets }));
    let states = json!({ "data": {
        "pr0": { "pullRequest": { "state": "MERGED", "headRefOid": "h", "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "contexts": { "nodes": [run_check(json!(1), "a", "COMPLETED", json!("FAILURE"), false, suite(json!(1), "COMPLETED", "w"))] } } } }] } } },
        "pr1": { "pullRequest": null },
    }, "errors": [{ "message": "gone" }] });
    q.push(json!({ "fn": "statesOf", "answer": states, "n": 3 }));
    q.push(json!({ "fn": "statesOf", "answer": { "errors": [{ "message": "no" }] }, "n": 1 }));
    for pr in [
        json!({ "reviewDecision": "APPROVED" }),
        json!({ "reviewDecision": "REVIEW_REQUIRED", "reviews": [] }),
        json!({ "reviews": [{ "author": { "login": "a" }, "state": "APPROVED", "authorAssociation": "MEMBER" }, { "author": { "login": "a" }, "state": "COMMENTED" }] }),
        json!({ "reviews": [{ "author": { "login": "a" }, "state": "APPROVED", "authorAssociation": "OWNER" }, { "author": { "login": "a" }, "state": "DISMISSED" }] }),
        json!({ "reviews": [{ "author": null, "state": "APPROVED" }, { "author": { "login": "b" }, "state": "APPROVED", "authorAssociation": "CONTRIBUTOR" }] }),
        json!({ "reviews": "x" }),
        json!(null),
    ] {
        q.push(json!({ "fn": "approvedByReviews", "pr": pr }));
    }
    q.push(json!({ "fn": "unreadable", "label": "o/r#7", "number": 7, "url": "https://github.com/o/r/pull/7", "times": 5, "error": "gh failed: x" }));
    q
}

#[test]
fn the_pure_parts_answer_as_the_typescript_does() {
    let mut questions = pure_questions();
    // Notes for what compare found (the news a wait returns).
    let news: Vec<Value> = questions
        .iter()
        .filter(|q| q["fn"] == "compare")
        .map(rust_pure)
        .filter_map(|c| c["news"]["news"].as_object().cloned().map(Value::Object))
        .collect();
    for n in news.iter().take(40) {
        questions.push(json!({ "fn": "note", "news": n }));
    }
    questions.push(json!({ "fn": "note", "news": { "nope": 1 } }));
    let Some(ts) = typescript(&json!({ "ask": questions })) else {
        return;
    };
    assert_eq!(ts.len(), questions.len());
    let mut differ = vec![];
    for (q, want) in questions.iter().zip(&ts) {
        let got = rust_pure(q);
        // What goes to the agent, as text (key order included); the rest as values.
        let same = if matches!(q["fn"].as_str(), Some("compare" | "summary" | "unreadable")) {
            js::stringify(&got) == js::stringify(want)
        } else {
            &got == want
        };
        if !same {
            differ.push(format!(
                "{}\n  rust: {}\n  ts:   {}",
                js::stringify(q).chars().take(300).collect::<String>(),
                js::stringify(&got).chars().take(600).collect::<String>(),
                js::stringify(want).chars().take(600).collect::<String>()
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} differ:\n{}",
        differ.len(),
        questions.len(),
        differ.join("\n")
    );
    eprintln!("{} questions, the same answers", questions.len());
}

// ---- Gh, over the fake GitHub -------------------------------------------------------------------------------------

/// A copy of the fake GitHub behind a recorder of every call's arguments and GitHub and git variables.
struct Recorded {
    dir: PathBuf,
}

impl Recorded {
    fn new(dir: &Path, state: &Value) -> Recorded {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("github.json"), state.to_string()).unwrap();
        let script = format!(
            "#!/bin/sh\n{{ printf 'CALL'; for a; do printf '\\037%s' \"$a\"; done; printf '\\n'; env | grep -E '^(GH_|GIT_|GITHUB_|DBUS_SESSION_BUS_ADDRESS=|NO_COLOR=|HUNTAWAY_GH)' | LC_ALL=C sort; printf 'END\\n'; }} >> '{}/log'\nHUNTAWAY_FAKE_GH_STATE='{}/github.json' exec '{}' \"$@\"\n",
            dir.display(),
            dir.display(),
            env!("CARGO_BIN_EXE_fake-gh")
        );
        let bin = dir.join("gh");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Recorded {
            dir: dir.to_owned(),
        }
    }

    fn config(&self, exe: &str) -> Value {
        json!({
            "ghBin": self.dir.join("gh"),
            "cacheDir": self.dir.join("cache"),
            "dataDir": self.dir.join("data"),
            "home": self.dir,
            "exe": exe,
            "agentEnv": { "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1", "GH_TOKEN": "ambient" },
        })
    }

    /// The log and the state, with this copy's folder and config folders' ids masked.
    fn masked(&self, text: &str) -> String {
        let dir = self.dir.to_string_lossy();
        let mut out = text.replace(dir.as_ref(), "<dir>");
        // `gh-account/<uuid>`.
        while let Some(i) = out.find("gh-account/") {
            let start = i + "gh-account/".len();
            let end = out[start..]
                .find(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
                .map_or(out.len(), |e| start + e);
            out.replace_range(i..end, "gh-acct/<id>");
        }
        out
    }

    fn log(&self) -> String {
        self.masked(&std::fs::read_to_string(self.dir.join("log")).unwrap_or_default())
    }

    fn state(&self) -> String {
        self.masked(&std::fs::read_to_string(self.dir.join("github.json")).unwrap())
    }
}

fn gh_state() -> Value {
    let pull = |n: i64, head: &str, more: Value| {
        let mut p = json!({ "title": format!("PR {n}"), "body": "", "state": "OPEN", "base": "main", "number": n, "head": head });
        for (k, v) in more.as_object().cloned().unwrap_or_default() {
            p[k] = v;
        }
        p
    };
    json!({
        "accounts": [
            { "host": "github.com", "login": "me", "token": "tok-me" },
            { "host": "github.com", "login": "other", "token": "tok-other", "active": true },
            { "host": "ghe.example.com", "login": "me", "token": "tok-ghe" },
        ],
        "help": { "pr view": "USAGE\n  gh pr view [<number> | <url> | <branch>] [flags]\n\nFLAGS\n  -c, --comments   View pull request comments\n" },
        "routes": { "release list": { "stdout": "" } },
        "repos": { "o/r": {
            "pulls": [
                pull(1, "x", json!({ "checks": [{ "name": "ci", "state": "PENDING", "bucket": "pending" }] })),
                pull(6, "a", json!({ "stack": 4, "state": "MERGED", "merged_at": "2026-11-09T00:00:00Z" })),
                pull(7, "b", json!({ "stack": 4 })),
                pull(8, "c", json!({ "stack": 5 })),
                pull(9, "d", json!({})),
            ],
            "stacks": { "4": [6, 7], "5": [7, 8] },
            "issues": [{ "number": 20, "title": "Bug", "body": "b", "state": "OPEN" }],
            "runs": [{ "databaseId": 5, "workflowName": "ci", "headBranch": "x", "log": "the log" }],
        } },
    })
}

fn gh_ops(work: &str) -> Vec<Value> {
    let run = |tool: &str, args: Value, account: Option<&str>, gate: Option<&str>| json!({ "op": "run", "tool": tool, "args": args, "account": account, "gate": gate, "cwd": work });
    vec![
        run(
            "pr_view",
            json!({ "pr": "1", "repo": "o/r" }),
            Some("me"),
            None,
        ),
        run(
            "pr_view",
            json!({ "pr": "1", "repo": "o/r", "comments": true }),
            None,
            None,
        ),
        run(
            "pr_view",
            json!({ "pr": "1", "repo": "o/r" }),
            Some("nobody"),
            None,
        ),
        run(
            "gh",
            json!({ "args": ["pr", "view", "https://evil.example.com/o/r/pull/1"] }),
            Some("me"),
            None,
        ),
        run(
            "gh",
            json!({ "args": ["pr", "view", "1", "--repo", "o/r"] }),
            Some("me"),
            None,
        ),
        run(
            "gh",
            json!({ "args": ["pr", "--repo=o/r", "merge", "1"] }),
            None,
            Some("Merging is disabled: not approved"),
        ),
        run(
            "api",
            json!({ "endpoint": "repos/o/r/pulls/1/merge", "method": "PUT" }),
            Some("me"),
            Some("no"),
        ),
        run("gh", json!({ "args": ["no-such-command"] }), None, None),
        run("gh", json!({ "args": ["release", "list"] }), None, None),
        run(
            "pr_checks",
            json!({ "pr": "1", "repo": "o/r" }),
            Some("me"),
            None,
        ),
        run(
            "pr_list",
            json!({ "repo": "o/r", "state": "all", "limit": 2 }),
            None,
            None,
        ),
        run(
            "pr_create",
            json!({ "repo": "o/r", "title": "New", "body": "Body\n", "head": "feature", "draft": true }),
            Some("me"),
            None,
        ),
        run(
            "pr_comment",
            json!({ "repo": "o/r", "pr": "1", "body": "hello" }),
            Some("me"),
            None,
        ),
        run(
            "pr_edit",
            json!({ "repo": "o/r", "pr": "1", "title": "Renamed" }),
            None,
            None,
        ),
        run(
            "issue_view",
            json!({ "repo": "o/r", "issue": "20", "comments": true }),
            Some("me"),
            None,
        ),
        run(
            "issue_create",
            json!({ "repo": "o/r", "title": "T", "labels": ["a", "b"] }),
            Some("me"),
            None,
        ),
        run(
            "run_list",
            json!({ "repo": "o/r", "branch": "x" }),
            None,
            None,
        ),
        run(
            "run_view",
            json!({ "repo": "o/r", "run_id": "5", "log_failed": true }),
            Some("me"),
            None,
        ),
        run(
            "api",
            json!({ "repo": "o/r", "endpoint": "repos/{owner}/{repo}", "fields": { "b": true, "a": "x" } }),
            Some("me"),
            None,
        ),
        run(
            "pr_merge",
            json!({ "pr": "https://github.com/o/r/pull/8" }),
            None,
            None,
        ),
        run(
            "pr_merge",
            json!({ "pr": "https://github.com/o/r/pull/7", "auto": true }),
            None,
            None,
        ),
        run(
            "pr_merge",
            json!({ "pr": "https://github.com/o/r/pull/7", "method": "squash", "delete_branch": true }),
            Some("me"),
            None,
        ),
        run(
            "pr_merge",
            json!({ "pr": "https://github.com/o/r/pull/9" }),
            None,
            None,
        ),
        run("pr_view", json!({ "dir": "/nonexistent/dir" }), None, None),
        run("git_push", json!({ "branch": "main" }), Some("me"), None),
        json!({ "op": "gh", "args": ["pr", "view", "1", "--json", "state"], "account": "me", "repo": "o/r", "cwd": work }),
        json!({ "op": "gh", "args": ["api", "graphql", "-f", "query=q", "--hostname", "ghe.example.com"], "account": "ghe.example.com/me", "cwd": work }),
        json!({ "op": "gh", "args": ["auth", "status"], "account": "bad name!", "cwd": work }),
        json!({ "op": "shellEnv", "account": "me" }),
        json!({ "op": "shellEnv", "account": "nobody" }),
        json!({ "op": "fetchEnv", "cwd": work, "account": "me", "url": "https://github.com/o/r.git" }),
        json!({ "op": "fetchEnv", "cwd": work, "account": "nobody", "url": "https://github.com/o/r.git" }),
        json!({ "op": "fetchEnv", "cwd": work, "account": "me", "url": "git@github.com:o/r.git" }),
    ]
}

async fn rust_op(gh: &Gh, q: &Value) -> Value {
    let refused = |m: String| json!({ "refused": m });
    match q["op"].as_str().unwrap() {
        "run" => {
            let gate = q["gate"].as_str().map(str::to_owned);
            let r = GhRun {
                cwd: q["cwd"].as_str().map(str::to_owned),
                account: q["account"].as_str().and_then(parse_account),
                merge_gate: Arc::new(move || {
                    let g = gate.clone();
                    Box::pin(async move { g })
                }),
            };
            match gh
                .run(q["tool"].as_str().unwrap(), &obj(&q["args"]), &r)
                .await
            {
                Ok(o) => json!({ "text": o.text, "failed": o.failed }),
                Err(e) => refused(e.message),
            }
        }
        "gh" => {
            let options = GhCallOptions {
                cwd: q["cwd"].as_str().map(str::to_owned),
                account: q["account"].as_str().map(str::to_owned),
                repo: q["repo"].as_str().map(str::to_owned),
                ..Default::default()
            };
            match gh.gh(&strs(&q["args"]), &options).await {
                Ok(o) => json!({ "code": o.code, "stdout": o.stdout, "stderr": o.stderr }),
                Err(e) => refused(e.message),
            }
        }
        "shellEnv" => match gh.shell_env(q["account"].as_str()).await {
            Ok(env) => Value::Object(
                env.into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect(),
            ),
            Err(e) => refused(e.message),
        },
        "fetchEnv" => {
            let env = gh
                .fetch_env(
                    q["cwd"].as_str().unwrap(),
                    q["account"].as_str(),
                    q["url"].as_str().unwrap(),
                )
                .await;
            Value::Object(
                env.into_iter()
                    .map(|(k, v)| (k, v.map_or(Value::Null, Value::String)))
                    .collect(),
            )
        }
        other => panic!("unknown op {other}"),
    }
}

#[tokio::test]
async fn gh_runs_gh_as_the_typescript_does() {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    // One working folder for both, a repository with an origin on GitHub.
    let work = base.join("work").to_string_lossy().into_owned();
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&work)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["remote", "add", "origin", "ssh://git@127.0.0.1:1/o/r.git"]);
    git(&["config", "http.extraHeader", "Authorization: x"]);
    let ops = gh_ops(&work);
    let state = gh_state();
    let (ts_dir, rs_dir) = (
        Recorded::new(&base.join("ts"), &state),
        Recorded::new(&base.join("rs"), &state),
    );
    let exe = "/opt/huntaway";
    let Some(ts) = typescript(&json!({ "config": ts_dir.config(exe), "ask": ops })) else {
        return;
    };
    let config = rs_dir.config(exe);
    let agent_env: Vec<(String, Option<String>)> = obj(&config["agentEnv"])
        .into_iter()
        .map(|(k, v)| (k, v.as_str().map(str::to_owned)))
        .collect();
    let gh = Gh::new(
        GhConfig {
            gh_bin: config["ghBin"].as_str().unwrap().into(),
            path: std::env::var("PATH").unwrap_or_default(),
            cache_dir: config["cacheDir"].as_str().unwrap().into(),
            data_dir: config["dataDir"].as_str().unwrap().into(),
            exe: Some(exe.into()),
            home: config["home"].as_str().unwrap().into(),
            agent_env: agent_env.clone(),
        },
        Git::new(agent_env),
    );
    let mut differ = vec![];
    for (q, want) in ops.iter().zip(&ts) {
        let got = rust_op(&gh, q).await;
        let (got, want) = (
            rs_dir.masked(&js::stringify(&got)),
            ts_dir.masked(&js::stringify(want)),
        );
        // An env's order is no one's: compared as values.
        let same = if q["op"] == "fetchEnv" || q["op"] == "shellEnv" {
            serde_json::from_str::<Value>(&got).unwrap()
                == serde_json::from_str::<Value>(&want).unwrap()
        } else {
            got == want
        };
        if !same {
            differ.push(format!(
                "{}\n  rust: {got}\n  ts:   {want}",
                js::stringify(q)
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} differ:\n{}",
        differ.len(),
        ops.len(),
        differ.join("\n")
    );
    let (rl, tl) = (rs_dir.log(), ts_dir.log());
    if rl != tl {
        let first = rl
            .lines()
            .zip(tl.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        let around = |s: &str| {
            s.lines()
                .skip(first.saturating_sub(3))
                .take(8)
                .collect::<Vec<_>>()
                .join("\n")
        };
        panic!(
            "gh's calls differ at line {first}:\n--- rust\n{}\n--- ts\n{}",
            around(&rl),
            around(&tl)
        );
    }
    assert_eq!(
        rs_dir.state(),
        ts_dir.state(),
        "the fake GitHub's states differ"
    );
    // The recorder saw what matters: the account's private config, gh's settings, the git hardening, no token.
    for line in [
        "GH_CONFIG_DIR=<dir>/cache/huntaway/gh-acct/<id>",
        "GH_PROMPT_DISABLED=1",
        "GIT_CONFIG_VALUE_0=/dev/null",
        "DBUS_SESSION_BUS_ADDRESS=disabled:",
    ] {
        assert!(rl.lines().any(|l| l == line), "no {line} in:\n{rl}");
    }
    assert!(
        !rl.contains("GH_TOKEN=ambient\nGH_CONFIG_DIR"),
        "a token went with an account's call"
    );
    eprintln!(
        "{} operations, {} gh calls: the same",
        ops.len(),
        rl.matches("CALL").count()
    );
}
