//! The `gh` server's tools, as the commands they run.

use serde_json::Value;

use super::accounts::refuse;
use crate::platform::text::some;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    /// Whether it is git, rather than `gh`.
    pub git: bool,
    pub args: Vec<String>,
    pub ok_codes: &'static [i32],
    pub repo: Option<String>,
}

/// An argument that is text and not blank.
pub fn trimmed(a: &Value, key: &str) -> Option<String> {
    a[key].as_str().and_then(some)
}
fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}
/// The strings of a list.
pub fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect()
}

struct Building<'a> {
    a: &'a Value,
    args: Vec<String>,
}
impl Building<'_> {
    fn words(&mut self, words: &[&str]) -> &mut Self {
        self.args.extend(words.iter().map(|w| (*w).to_owned()));
        self
    }
    fn flag(&mut self, name: &str, value: Option<impl AsRef<str>>) -> &mut Self {
        self.args.extend(value.map(|v| format!("--{name}={}", v.as_ref())));
        self
    }
    fn flags(&mut self, names: &[&str]) -> &mut Self {
        for name in names {
            let value = trimmed(self.a, name);
            self.flag(name, value);
        }
        self
    }
    fn text(&self, key: &str) -> Option<String> {
        self.a[key].as_str().map(str::to_owned)
    }
    fn yes(&self, key: &str) -> bool {
        self.a[key] == true
    }
    fn when(&mut self, key: &str, word: &str) -> &mut Self {
        if self.yes(key) {
            self.args.push(word.into());
        }
        self
    }
    fn target(&mut self, key: &str) -> Result<&mut Self, String> {
        match trimmed(self.a, key) {
            Some(v) if v.starts_with('-') => Err(format!("bad {key}: {v}")),
            v => {
                self.args.extend(v);
                Ok(self)
            }
        }
    }
    fn limit(&mut self) -> &mut Self {
        let n = self.a["limit"].as_u64().map(|n| n.to_string());
        self.flag("limit", n)
    }
    fn json(&mut self, fields: &str, more: &str) -> &mut Self {
        let more = if self.yes("comments") { more } else { "" };
        self.flag("json", Some(format!("{fields}{more}")))
    }
}

/// The command a tool's call runs, or why it can't.
#[allow(clippy::too_many_lines)] // A table of the tools.
pub fn command(tool: &str, a: &Value) -> Result<Command, String> {
    let mut b = Building { a, args: vec![] };
    let mut ok_codes: &'static [i32] = &[0];
    match tool {
        "pr_create" => {
            b.words(&["pr", "create"]);
            match (trimmed(a, "title"), b.text("body")) {
                (Some(title), body) => drop(b.flag("title", Some(title)).flag("body", Some(body.unwrap_or_default()))),
                (None, Some(_)) => return Err("give a title with the body, or neither to fill both from the commits".into()),
                (None, None) => drop(b.words(&["--fill"])),
            }
            b.flags(&["base", "head"]).when("draft", "--draft");
        }
        "pr_view" => drop(b.words(&["pr", "view"]).target("pr")?.json(
            "number,title,state,isDraft,url,author,headRefName,baseRefName,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,body",
            ",comments,reviews",
        )),
        "pr_list" => {
            b.words(&["pr", "list"]).flags(&["state", "head", "base", "author", "search"]).limit();
            b.flag("json", Some("number,title,state,isDraft,url,author,headRefName,baseRefName,updatedAt"));
        }
        "pr_checks" => {
            b.words(&["pr", "checks"]).target("pr")?.flag("json", Some("name,state,bucket,workflow,link,startedAt,completedAt"));
            ok_codes = &[0, 8];
        }
        "pr_diff" => drop(b.words(&["pr", "diff"]).target("pr")?.when("name_only", "--name-only")),
        "pr_comment" | "issue_comment" => {
            let what = tool.trim_end_matches("_comment");
            b.words(&[what, "comment"]).target(what)?;
            let body = b.text("body").ok_or("body is required")?;
            b.flag("body", Some(body));
        }
        "pr_edit" => {
            let before = b.words(&["pr", "edit"]).target("pr")?.args.len();
            let body = b.text("body");
            b.flags(&["title"]).flag("body", body).flags(&["base"]);
            if b.args.len() == before {
                return Err("nothing to change: give a title, body or base".into());
            }
        }
        "pr_merge" => {
            let given = trimmed(a, "pr").filter(|n| digits(n)).zip(trimmed(a, "repo"));
            let (number, repo) = given.ok_or("pr_merge needs the PR's number and repository")?;
            let method = trimmed(a, "method").unwrap_or_else(|| "merge".into());
            if !["merge", "squash", "rebase"].contains(&method.as_str()) {
                return Err(format!("unknown merge method {method}"));
            }
            b.words(&["pr", "merge", &number]).flag("repo", Some(repo)).words(&[&format!("--{method}")]);
            b.when("auto", "--auto").when("delete_branch", "--delete-branch");
        }
        "issue_view" => drop(b.words(&["issue", "view"]).target("issue")?.json("number,title,state,url,author,assignees,labels,createdAt,body", ",comments")),
        "issue_list" => {
            b.words(&["issue", "list"]).flags(&["state", "label", "assignee", "search"]).limit();
            b.flag("json", Some("number,title,state,url,author,assignees,labels,updatedAt"));
        }
        "issue_create" => {
            let title = trimmed(a, "title").ok_or("title is required")?;
            let body = b.text("body").unwrap_or_default();
            b.words(&["issue", "create"]).flag("title", Some(title)).flag("body", Some(body));
            for label in strings(&a["labels"]) {
                b.flag("label", Some(label));
            }
        }
        "run_list" => {
            b.words(&["run", "list"]).flags(&["branch", "workflow"]).limit();
            b.flag("json", Some("databaseId,workflowName,displayTitle,headBranch,event,status,conclusion,url,createdAt"));
        }
        "run_view" => {
            let id = trimmed(a, "run_id").ok_or("run_id is required")?;
            if !digits(&id) {
                return Err(format!("bad run_id: {id}"));
            }
            b.words(&["run", "view", &id]).when("log_failed", "--log-failed");
        }
        "api" => {
            let endpoint = trimmed(a, "endpoint").ok_or("endpoint is required")?;
            if endpoint.starts_with('-') {
                return Err(format!("bad endpoint: {endpoint}"));
            }
            b.words(&["api", &endpoint]).flags(&["method"]);
            for (k, v) in a["fields"].as_object().into_iter().flatten() {
                let (option, value) = match v {
                    Value::String(s) => ("--raw-field", s.clone()),
                    Value::Number(_) | Value::Bool(_) | Value::Null => ("--field", v.to_string()),
                    _ => return Err(format!("field {k}: only strings, numbers, booleans and null (use graphql variables or a string for more)")),
                };
                b.words(&[option, &format!("{k}={value}")]);
            }
            b.flags(&["jq"]).when("paginate", "--paginate");
        }
        "gh" => {
            b.args = strings(&a["args"]);
            if a["args"].as_array().is_none_or(|all| all.len() != b.args.len()) {
                return Err("args must be a list of strings".into());
            }
            if b.args.is_empty() {
                return Err("args is empty".into());
            }
            if let Some(why) = refuse(&b.args) {
                return Err(why);
            }
        }
        "git_push" => {
            b.words(&["push"]).when("force_with_lease", "--force-with-lease");
            let remote = trimmed(a, "remote").unwrap_or_else(|| "origin".into());
            let branch = trimmed(a, "branch").unwrap_or_else(|| "HEAD".into());
            if remote.starts_with('-') || branch.starts_with('-') {
                return Err("bad remote or branch".into());
            }
            if !is_branch_name(&branch) {
                return Err("branch must be a branch name".into());
            }
            b.words(&["-u", &remote, &branch]);
            return Ok(Command { git: true, args: b.args, ok_codes, repo: None });
        }
        _ => return Err(format!("unknown tool {tool}")),
    }
    Ok(Command { git: false, args: b.args, ok_codes, repo: trimmed(a, "repo") })
}

/// Whether it is a branch's name, and not a refspec that pushes elsewhere or deletes.
fn is_branch_name(b: &str) -> bool {
    let bad = |c: char| c.is_control() || c.is_whitespace() || ":^~*?[\\".contains(c);
    !b.is_empty()
        && !b.starts_with(['-', '+', '/'])
        && !b.ends_with(['/', '.'])
        && b != "@"
        && !["..", "//", "@{"].iter().any(|x| b.contains(x))
        && !b.contains(bad)
        && b.split('/').all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// A pull request's number and repository, from its address.
pub fn pr_from_url(url: &str) -> Option<(String, String)> {
    let t = url.trim();
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://"))?;
    match rest.split('/').collect::<Vec<_>>()[..] {
        [host, owner, name, "pull", number] if !number.is_empty() && digits(number) => {
            Some((number.into(), if host == "github.com" { format!("{owner}/{name}") } else { format!("{host}/{owner}/{name}") }))
        }
        _ => None,
    }
}

/// Whether a call may merge a pull request.
pub fn merges(tool: &str, a: &Value) -> bool {
    let mentions = |s: &str| s.to_lowercase().contains("merge");
    match tool {
        "pr_merge" => true,
        "gh" => {
            let args = strings(&a["args"]);
            let has = |w: &str| args.iter().any(|x| x.eq_ignore_ascii_case(w));
            let from_file = args.iter().any(|x| x.starts_with("--input") || x.starts_with('@') || x.contains("=@"));
            (has("pr") && has("merge")) || (has("api") && (from_file || mentions(&args.join(" "))))
        }
        "api" => mentions(&a.to_string()),
        _ => false,
    }
}

const MAX_OUTPUT: usize = 60_000;
/// The start and the end of what is too long, each as many bytes as there may be, less a character that would be cut.
pub fn clip(s: &str) -> String {
    if s.len() <= MAX_OUTPUT {
        return s.to_owned();
    }
    let floor = |at: usize| (0..=at).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
    let (head, tail) = (floor(MAX_OUTPUT / 2), floor(s.len() - MAX_OUTPUT / 2));
    format!("{}\n\n[… {} bytes cut …]\n\n{}", &s[..head], tail - head, &s[tail..])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(tool: &str, a: &Value) -> String {
        command(tool, a).map_or_else(|e| format!("! {e}"), |c| c.args.join(" "))
    }

    #[test]
    fn each_tool_is_a_command() {
        assert_eq!(line("pr_create", &json!({"title": " A ", "base": "main", "draft": true})), "pr create --title=A --body= --base=main --draft");
        assert_eq!(line("pr_create", &json!({"body": "x"})), "! give a title with the body, or neither to fill both from the commits");
        assert_eq!(line("pr_merge", &json!({"pr": "4", "repo": "o/r", "method": "squash"})), "pr merge 4 --repo=o/r --squash");
        assert_eq!(line("pr_view", &json!({"pr": "-x"})), "! bad pr: -x");
        assert_eq!(line("api", &json!({"endpoint": "x", "fields": {"b": 1, "a": "z", "c": null}})), "api x --field b=1 --raw-field a=z --field c=null");
        assert_eq!(line("git_push", &json!({"branch": "a:b"})), "! branch must be a branch name");
        assert_eq!(line("git_push", &json!({})), "push -u origin HEAD");
        assert_eq!(line("gh", &json!({"args": ["pr", 1]})), "! args must be a list of strings");
        assert!(line("gh", &json!({"args": ["auth", "token"]})).starts_with("! gh auth isn't"));
    }

    #[test]
    fn long_output_is_cut_by_bytes() {
        assert_eq!(clip(&"木".repeat(20_000)), "木".repeat(20_000));
        // 75,000 bytes, of which 30,000 is the end of a character and 45,000 too.
        assert_eq!(clip(&"木".repeat(25_000)), format!("{0}\n\n[… 15000 bytes cut …]\n\n{0}", "木".repeat(10_000)));
        let cut = clip(&format!("a{}", "木".repeat(25_000)));
        assert_eq!(cut, format!("a{}\n\n[… 15003 bytes cut …]\n\n{}", "木".repeat(9_999), "木".repeat(10_000)));
    }

    #[test]
    fn what_may_merge() {
        assert!(merges("gh", &json!({"args": ["pr", "Merge", "1"]})) && merges("gh", &json!({"args": ["api", "x", "--input", "f"]})));
        assert!(merges("api", &json!({"endpoint": "repos/o/r/pulls/1/merge"})) && !merges("pr_view", &json!({})));
        assert_eq!(pr_from_url("https://ghe.io/o/r/pull/12\n"), Some(("12".into(), "ghe.io/o/r".into())));
        assert_eq!(pr_from_url("https://github.com/o/r/pull/x"), None);
    }
}
