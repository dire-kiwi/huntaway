//! A pull request as one read finds it, how its checks stand, and what in it is news to an agent.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contract::types::PrChecksOutcome as Outcome;
use crate::git::run::Tried;
use crate::platform::text::head;

/// What can end a wait on a pull request, besides its being merged or closed.
pub const EVENTS: [&str; 4] = ["checks_failed", "checks_passed", "comments", "conflicts"];
/// What every wait ends on, whatever it asks for: one on checks alone would never end once the pull request conflicts.
pub const ALWAYS: [&str; 3] = ["checks_failed", "checks_passed", "conflicts"];
/// The most comments a wait lists, and how much of each one's text.
const LISTED: usize = 20;
const BODY_MAX: usize = 800;
/// How many comments are kept as seen, besides those the latest read still finds.
const SEEN_MAX: usize = 2000;

macro_rules! threads_field {
    ($args:literal) => {
        concat!(
            "reviewThreads(first: 100",
            $args,
            ") { pageInfo { hasNextPage endCursor } nodes { path comments(last: 20) { nodes { id author { __typename login } authorAssociation body url createdAt path line originalLine } } } }"
        )
    };
}
macro_rules! checks_fields {
    () => {
        "commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) { nodes {
        __typename
        ... on CheckRun { databaseId name status conclusion detailsUrl isRequired(pullRequestNumber: $number) checkSuite { databaseId status workflowRun { workflow { name } } } }
        ... on StatusContext { context state targetUrl createdAt isRequired(pullRequestNumber: $number) }
      } } } } } }"
    };
}
/// The fields `checks_of` reads, for a query whose pull request's number is `$number`.
pub const CHECKS: &str = concat!("headRefOid ", checks_fields!());
/// What a read asks for.
pub const QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      url number title state isDraft baseRefName headRefOid mergeable mergeStateStatus reviewDecision
      ",
    checks_fields!(),
    "
      comments(last: 50) { nodes { id author { __typename login } authorAssociation body url createdAt } }
      reviews(last: 50) { nodes { id author { __typename login } authorAssociation state body url submittedAt } }
      ",
    threads_field!(""),
    "
    }
  }
}"
);
/// What it asks for the review threads after the first page's.
pub const THREADS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $after: String!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      ",
    threads_field!(", after: $after"),
    "
    }
  }
}"
);

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}
fn lower(v: &Value) -> Option<String> {
    v.as_str().map(str::to_lowercase)
}
fn nodes(v: &Value) -> &[Value] {
    v["nodes"].as_array().map_or(&[], Vec::as_slice)
}
/// A number or a text, as text.
fn id(v: &Value) -> Option<String> {
    v.as_i64().map(|n| n.to_string()).or_else(|| text(v))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Passed,
    Failed,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    /// One run of it: a check run's id, or a status's context and time.
    pub key: String,
    pub name: String,
    pub state: CheckState,
    /// How it ended (`failure`, `cancelled`…), or its status while it runs.
    pub conclusion: String,
    pub url: Option<String>,
    pub required: bool,
    /// The GitHub Actions job it is, whose log can be read.
    pub job: Option<i64>,
}
impl Check {
    pub fn is(&self, state: CheckState) -> bool {
        self.state == state
    }
}

/// The checks of a pull request read with `CHECKS`.
pub fn checks_of(pr: &Value) -> Vec<Check> {
    let mut checks = vec![];
    // The workflow runs that haven't ended: their name, status, and whether one of their jobs is pending.
    let mut running: BTreeMap<String, (String, String, bool)> = BTreeMap::new();
    for c in nodes(&pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]) {
        let required = c["isRequired"] == true;
        match c["__typename"].as_str() {
            Some("CheckRun") => {
                let (status, conclusion) = (lower(&c["status"]).unwrap_or_default(), lower(&c["conclusion"]).unwrap_or_default());
                let state = match conclusion.as_str() {
                    _ if status != "completed" => CheckState::Pending,
                    "failure" | "cancelled" | "timed_out" | "action_required" | "startup_failure" => CheckState::Failed,
                    _ => CheckState::Passed,
                };
                let suite = &c["checkSuite"];
                let run = suite["workflowRun"].as_object();
                let workflow = suite["workflowRun"]["workflow"]["name"].as_str().filter(|w| !w.is_empty());
                let name = c["name"].as_str().unwrap_or("check");
                let id_ = id(&c["databaseId"]).unwrap_or_default();
                if let (Some(_), Some(key), Some(at)) = (run, id(&suite["databaseId"]), lower(&suite["status"]).filter(|s| s != "completed")) {
                    let was = running.get(&key).is_some_and(|r| r.2);
                    running.insert(key, (workflow.unwrap_or("workflow").to_owned(), at, was || state == CheckState::Pending));
                }
                checks.push(Check {
                    key: format!("run:{id_}"),
                    name: workflow.map_or_else(|| name.to_owned(), |w| format!("{w} / {name}")),
                    state,
                    conclusion: if state == CheckState::Pending { status } else { conclusion },
                    url: text(&c["detailsUrl"]),
                    required,
                    job: run.and_then(|_| id_.parse().ok()),
                });
            }
            Some("StatusContext") => {
                let status = lower(&c["state"]).unwrap_or_default();
                let state = match status.as_str() {
                    "success" => CheckState::Passed,
                    "failure" | "error" => CheckState::Failed,
                    _ => CheckState::Pending,
                };
                let name = c["context"].as_str().unwrap_or("status").to_owned();
                let key = format!("status:{name}:{}", c["createdAt"].as_str().unwrap_or_default());
                checks.push(Check { key, name, state, conclusion: status, url: text(&c["targetUrl"]), required, job: None });
            }
            _ => {}
        }
    }
    // A run makes a job's check only once the jobs it needs have ended: until the run has, it is pending.
    let to_start = running.into_iter().filter(|(_, r)| !r.2).map(|(suite, (workflow, status, _))| Check {
        key: format!("suite:{suite}"),
        name: format!("{workflow} / jobs still to start"),
        state: CheckState::Pending,
        conclusion: status,
        url: None,
        required: false,
        job: None,
    });
    checks.extend(to_start);
    checks
}

/// Whether the checks that have to pass did: the required ones, or all of them if none is.
pub fn passed(checks: &[Check]) -> bool {
    let some = checks.iter().any(|c| c.required);
    let mut gate = checks.iter().filter(|c| c.required || !some).peekable();
    gate.peek().is_some() && gate.all(|c| c.is(CheckState::Passed))
}
pub fn outcome(checks: &[Check]) -> Outcome {
    match checks {
        [] => Outcome::None,
        _ if checks.iter().any(|c| c.is(CheckState::Failed)) => Outcome::Failed,
        _ if passed(checks) => Outcome::Passed,
        _ => Outcome::Pending,
    }
}

/// A comment, review or review comment.
#[derive(Clone, Debug, Default)]
pub struct Remark {
    pub id: String,
    pub author: Option<String>,
    pub bot: bool,
    /// Its author's in the repository: owner, member, collaborator, contributor, none…
    pub association: Option<String>,
    pub kind: &'static str,
    pub review_state: Option<String>,
    pub path: Option<String>,
    pub line: Option<i64>,
    pub body: String,
    pub url: Option<String>,
    pub at: Option<String>,
}
impl Remark {
    fn read(n: &Value, kind: &'static str) -> Self {
        Self {
            id: text(&n["id"]).unwrap_or_default(),
            author: text(&n["author"]["login"]),
            bot: n["author"]["__typename"] == "Bot",
            association: lower(&n["authorAssociation"]),
            kind,
            body: text(&n["body"]).unwrap_or_default(),
            url: text(&n["url"]),
            at: text(&n["createdAt"]),
            ..Self::default()
        }
    }
    /// Whether its author can push to the repository.
    pub fn by_maintainer(&self) -> bool {
        matches!(self.association.as_deref(), Some("owner" | "member" | "collaborator"))
    }
    /// A review whose comments say what it did.
    fn is_bare(&self) -> bool {
        self.kind == "review" && self.review_state.as_deref() == Some("commented") && self.body.trim().is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pr {
    pub viewer: String,
    pub url: String,
    pub number: i64,
    pub title: String,
    /// open, merged or closed.
    pub state: String,
    pub draft: bool,
    pub base: String,
    pub head: String,
    /// mergeable, conflicting, or unknown while GitHub works it out.
    pub mergeable: String,
    pub merge_state: Option<String>,
    pub review_decision: Option<String>,
    pub checks: Vec<Check>,
    pub remarks: Vec<Remark>,
}

/// GitHub's errors in an answer.
pub fn errors_of(v: &Value, otherwise: &str) -> String {
    let said: Vec<&str> = v["errors"].as_array().into_iter().flatten().filter_map(|e| e["message"].as_str()).collect();
    if said.is_empty() { otherwise.to_owned() } else { said.join("; ") }
}

pub fn parse_pr(v: &Value) -> Tried<Pr> {
    let pr = &v["data"]["repository"]["pullRequest"];
    if !pr.is_object() {
        return Err(errors_of(v, "GitHub didn't return the pull request"));
    }
    let mut remarks: Vec<Remark> = nodes(&pr["comments"]).iter().map(|n| Remark::read(n, "comment")).collect();
    // A review being written is its author's own.
    let reviews = nodes(&pr["reviews"]).iter().filter(|n| n["state"] != "PENDING");
    remarks.extend(reviews.map(|n| Remark { review_state: lower(&n["state"]), at: text(&n["submittedAt"]), ..Remark::read(n, "review") }));
    for thread in nodes(&pr["reviewThreads"]) {
        remarks.extend(nodes(&thread["comments"]).iter().map(|n| Remark {
            path: text(&n["path"]).or_else(|| text(&thread["path"])),
            line: n["line"].as_i64().or_else(|| n["originalLine"].as_i64()),
            ..Remark::read(n, "review_comment")
        }));
    }
    remarks.retain(|r| !r.id.is_empty());
    remarks.sort_by(|a, b| a.at.cmp(&b.at));
    let said = |key: &str| text(&pr[key]).unwrap_or_default();
    Ok(Pr {
        viewer: text(&v["data"]["viewer"]["login"]).unwrap_or_default(),
        url: said("url"),
        number: pr["number"].as_i64().unwrap_or(0),
        title: said("title"),
        state: lower(&pr["state"]).unwrap_or_else(|| "open".into()),
        draft: pr["isDraft"] == true,
        base: said("baseRefName"),
        head: said("headRefOid"),
        mergeable: lower(&pr["mergeable"]).unwrap_or_else(|| "unknown".into()),
        merge_state: lower(&pr["mergeStateStatus"]),
        review_decision: lower(&pr["reviewDecision"]),
        checks: checks_of(pr),
        remarks,
    })
}

/// Where the next page of an answer's review threads starts, if it has one.
pub fn next_threads(v: &Value) -> Option<String> {
    let page = &v["data"]["repository"]["pullRequest"]["reviewThreads"]["pageInfo"];
    if page["hasNextPage"] == true { text(&page["endCursor"]) } else { None }
}
/// Adds a page's review threads to an answer's own.
pub fn add_threads(v: &mut Value, page: &Value) -> Tried<()> {
    let more = &page["data"]["repository"]["pullRequest"]["reviewThreads"];
    let Value::Array(found) = &more["nodes"] else {
        return Err(parse_pr(page).err().unwrap_or_else(|| "GitHub didn't return the pull request's review threads".into()));
    };
    let threads = &mut v["data"]["repository"]["pullRequest"]["reviewThreads"];
    if let Some(all) = threads["nodes"].as_array_mut() {
        all.extend(found.iter().cloned());
    }
    threads["pageInfo"] = more["pageInfo"].clone();
    Ok(())
}

/// What an agent has been told about a pull request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// The head commit whose checks it was told about.
    pub head: Option<String>,
    /// Those of them that failed (`Check::key`).
    pub failed: Vec<String>,
    pub passed: bool,
    /// The comments and reviews it has seen, the latest last.
    pub remarks: Vec<String>,
    /// Whether it was told of a conflict that is still there.
    pub conflicting: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FailedCheck {
    pub conclusion: String,
    pub name: String,
    pub required: bool,
    pub url: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub failed: Vec<FailedCheck>,
    pub outcome: Outcome,
    pub passed: usize,
    pub pending: Vec<String>,
    pub required_checks: bool,
}
/// How a pull request stands, for its agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub base_branch: String,
    pub checks: Standing,
    pub draft: bool,
    pub head: String,
    pub merge_state: Option<String>,
    pub mergeable: String,
    pub review_decision: Option<String>,
    pub state: String,
    pub title: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub number: i64,
    pub url: String,
    #[serde(flatten)]
    pub state: State,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub at: Option<String>,
    pub author: Option<String>,
    pub body: String,
    pub kind: String,
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_association: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Null for a comment on a whole file, and left out of those on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<Option<i64>>,
}
/// News about a pull request: how it stands with what happened and the new comments, or why it couldn't be read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct News {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub url: String,
    #[serde(flatten)]
    pub state: Option<State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more_comments: Option<i64>,
}
impl News {
    pub fn failed(&self) -> &[FailedCheck] {
        self.state.as_ref().map_or(&[], |s| &s.checks.failed)
    }
}

/// What the tool tells the agent about a stored wait's news.
pub fn note(news: &Value) -> String {
    match serde_json::from_value::<News>(news.clone()) {
        Ok(news) => crate::prompts::pull_requests::pr_note(&news),
        Err(_) => "There's news about your pull request (see pull_request).".into(),
    }
}

pub fn failed_checks(checks: &[Check]) -> Vec<FailedCheck> {
    let failed = checks.iter().filter(|c| c.is(CheckState::Failed));
    failed.map(|c| FailedCheck { conclusion: c.conclusion.clone(), name: c.name.clone(), required: c.required, url: c.url.clone() }).collect()
}
pub fn summary(pr: &Pr) -> Summary {
    let checks = Standing {
        failed: failed_checks(&pr.checks),
        outcome: outcome(&pr.checks),
        passed: pr.checks.iter().filter(|c| c.is(CheckState::Passed)).count(),
        pending: pr.checks.iter().filter(|c| c.is(CheckState::Pending)).map(|c| c.name.clone()).collect(),
        required_checks: pr.checks.iter().any(|c| c.required),
    };
    let state = State {
        base_branch: pr.base.clone(),
        checks,
        draft: pr.draft,
        head: pr.head.clone(),
        merge_state: pr.merge_state.clone(),
        mergeable: pr.mergeable.clone(),
        review_decision: pr.review_decision.clone(),
        state: pr.state.clone(),
        title: pr.title.clone(),
    };
    Summary { number: pr.number, url: pr.url.clone(), state }
}

/// A comment's text without what HTML comments in it say (bots' metadata), and cut short.
fn body(said: &str) -> String {
    let (mut kept, mut rest) = (String::new(), said);
    while let Some((before, hidden)) = rest.split_once("<!--") {
        kept += before;
        rest = hidden.split_once("-->").map_or("", |(_, after)| after);
    }
    kept += rest;
    let kept = kept.trim();
    match kept.chars().count() {
        n if n > BODY_MAX => format!("{}… [{} more characters]", head(kept, BODY_MAX), n - BODY_MAX),
        _ => kept.to_owned(),
    }
}
fn comment(r: &Remark) -> Comment {
    Comment {
        at: r.at.clone(),
        author: r.author.clone(),
        body: body(&r.body),
        kind: r.kind.to_owned(),
        url: r.url.clone(),
        author_association: r.association.clone(),
        review_state: r.review_state.clone(),
        path: r.path.clone(),
        line: r.path.as_ref().map(|_| r.line),
    }
}

/// What a read found: what to keep as seen now, and the news with what the agent will have been told once it gets it.
pub struct Compared {
    pub quiet: Seen,
    pub news: Option<(News, Seen)>,
}

/// What of `events` is news in a pull request to an agent that was told `seen` (none before its first wait on it).
/// `waiting` for a wait, which a conflict also ends when it wants checks and none is running.
pub fn compare(seen: Option<&Seen>, pr: &Pr, events: &[&str], waiting: bool) -> Compared {
    let wants = |e: &str| events.contains(&e);
    let base = seen.cloned().unwrap_or_default();
    // Never news: the agent's own comments, those from before its first wait, and reviews whose comments say it all.
    let is_own = |r: &Remark| r.author.as_ref().is_some_and(|a| !pr.viewer.is_empty() && a.to_lowercase() == pr.viewer.to_lowercase());
    let mut known: HashSet<&str> = base.remarks.iter().map(String::as_str).collect();
    let mut remarks = base.remarks.clone();
    for r in pr.remarks.iter().filter(|r| seen.is_none() || is_own(r) || r.is_bare()) {
        if known.insert(&r.id) {
            remarks.push(r.id.clone());
        }
    }
    // Over the limit, the oldest that this read doesn't find go: one it finds would be news again.
    let visible: HashSet<&str> = pr.remarks.iter().map(|r| r.id.as_str()).collect();
    let trimmed = |ids: Vec<String>| {
        let mut extra = ids.len().saturating_sub(SEEN_MAX);
        let keep = |id: &String| {
            let drop = extra > 0 && !visible.contains(id.as_str());
            extra -= usize::from(drop);
            !drop
        };
        ids.into_iter().filter(keep).collect::<Vec<_>>()
    };
    // Unknown while GitHub works it out: only a clean answer ends a conflict.
    let conflicting = pr.mergeable == "conflicting";
    let quiet = Seen { remarks: trimmed(remarks), conflicting: base.conflicting && pr.mergeable != "mergeable", ..base };

    let mut told = quiet.clone();
    let mut found: Vec<&str> = vec![];
    let same_head = quiet.head.as_ref() == Some(&pr.head);
    let was = if same_head { quiet.clone() } else { Seen::default() };
    let failed: Vec<&str> = pr.checks.iter().filter(|c| c.is(CheckState::Failed) && !was.failed.contains(&c.key)).map(|c| c.key.as_str()).collect();
    let now_failed = wants("checks_failed") && !failed.is_empty();
    let now_passed = wants("checks_passed") && passed(&pr.checks) && !was.passed;
    if now_failed || now_passed {
        told.head = Some(pr.head.clone());
        told.passed = was.passed || now_passed;
        told.failed = was.failed;
        if now_failed {
            told.failed.extend(failed.into_iter().map(str::to_owned));
            found.push("checks_failed");
        }
        if now_passed {
            found.push("checks_passed");
        }
    }
    let new: Vec<&Remark> = pr.remarks.iter().filter(|r| !known.contains(r.id.as_str())).collect();
    let (mut comments, mut more) = (vec![], None);
    if wants("comments") && !new.is_empty() {
        found.push("comments");
        told.remarks.extend(new.iter().map(|r| r.id.clone()));
        told.remarks = trimmed(std::mem::take(&mut told.remarks));
        comments = new.iter().take(LISTED).map(|r| comment(r)).collect();
        more = i64::try_from(new.len().saturating_sub(LISTED)).ok().filter(|n| *n > 0);
    }
    let on_checks = wants("checks_failed") || wants("checks_passed");
    if wants("conflicts") && conflicting && !quiet.conflicting {
        found.push("conflicts");
        told.conflicting = true;
    } else if waiting && on_checks && conflicting && found.is_empty() && !pr.checks.iter().any(|c| c.is(CheckState::Pending)) {
        // GitHub runs no workflows on a pull request that conflicts, so the wait would never end. Said to each such
        // wait and not counted as told; not for the watcher of tasks in review, which would wake the agent every time.
        found.push("conflicts");
    }
    if pr.state == "merged" || pr.state == "closed" {
        found.push(&pr.state);
    }
    if found.is_empty() {
        return Compared { quiet, news: None };
    }
    let Summary { number, url, state } = summary(pr);
    let events = found.into_iter().map(str::to_owned).collect();
    Compared { quiet, news: Some((News { number, url, state: Some(state), error: None, events, comments, more_comments: more }, told)) }
}

/// The news for a wait whose pull request couldn't be read again and again.
pub fn unreadable(target: &super::target::Target, times: u32, error: &str) -> News {
    News {
        error: Some(format!("{} couldn't be read {times} times in a row: {error}", target.label())),
        events: vec!["unreadable".into()],
        number: target.number,
        url: target.url(),
        ..News::default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn answer(checks: Value) -> Value {
        json!({"data": {"viewer": {"login": "me"}, "repository": {"pullRequest": {
            "url": "https://github.com/o/r/pull/7", "number": 7, "title": "T", "state": "OPEN", "baseRefName": "main", "headRefOid": "abc",
            "mergeable": "MERGEABLE", "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": checks}}}}]},
            "comments": {"nodes": [
                {"id": "c1", "author": {"login": "Me"}, "authorAssociation": "OWNER", "body": "mine", "createdAt": "2026-01-02T00:00:00Z"},
                {"id": "c2", "author": {"login": "you"}, "authorAssociation": "MEMBER", "body": "a<!-- x -->b", "createdAt": "2026-01-01T00:00:00Z"}]},
            "reviews": {"nodes": [{"id": "r0", "state": "PENDING"}, {"id": "r1", "author": {"login": "you"}, "state": "COMMENTED", "body": " "}]},
            "reviewThreads": {"pageInfo": {"hasNextPage": true, "endCursor": "p2"}, "nodes": []},
        }}}})
    }
    fn run(id: i64, conclusion: Option<&str>, suite: &str) -> Value {
        json!({"__typename": "CheckRun", "databaseId": id, "name": format!("job{id}"), "status": if conclusion.is_some() { "COMPLETED" } else { "IN_PROGRESS" },
            "conclusion": conclusion, "checkSuite": {"databaseId": 1, "status": suite, "workflowRun": {"workflow": {"name": "CI"}}}})
    }

    #[test]
    fn a_running_workflow_whose_jobs_all_passed_is_still_pending() {
        let read = |checks| parse_pr(&answer(checks)).unwrap().checks;
        let first = read(json!([run(1, Some("SUCCESS"), "IN_PROGRESS")]));
        assert_eq!((first.len(), first[1].name.as_str(), outcome(&first)), (2, "CI / jobs still to start", Outcome::Pending));
        assert_eq!(outcome(&read(json!([run(1, Some("SUCCESS"), "COMPLETED")]))), Outcome::Passed);
        assert_eq!(outcome(&read(json!([run(1, Some("SUCCESS"), "IN_PROGRESS"), run(2, None, "IN_PROGRESS")]))), Outcome::Pending);
        let failed = read(json!([run(1, Some("TIMED_OUT"), "COMPLETED"), {"__typename": "StatusContext", "context": "s", "state": "PENDING"}]));
        assert_eq!((outcome(&failed), failed[0].job, failed[1].key.as_str()), (Outcome::Failed, Some(1), "status:s:"));
        assert_eq!(outcome(&[]), Outcome::None);
    }

    #[test]
    fn news_is_told_once() {
        let checks = json!([run(1, Some("FAILURE"), "COMPLETED")]);
        let mut pr = parse_pr(&answer(checks)).unwrap();
        assert_eq!(pr.remarks.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r1", "c2", "c1"]);
        let first = compare(None, &pr, &EVENTS, true);
        let (news, told) = first.news.unwrap();
        assert_eq!(news.events, ["checks_failed"], "what was said before the first wait isn't news");
        assert!(compare(Some(&told), &pr, &EVENTS, true).news.is_none());
        assert_eq!(compare(Some(&first.quiet), &pr, &EVENTS, true).news.unwrap().0.events, ["checks_failed"], "not told yet");

        pr.remarks.push(Remark { id: "c3".into(), author: Some("you".into()), kind: "comment", body: "x".repeat(900), ..Remark::default() });
        pr.mergeable = "conflicting".into();
        let (news, told) = compare(Some(&told), &pr, &EVENTS, true).news.unwrap();
        assert_eq!(news.events, ["comments", "conflicts"]);
        assert!(news.comments[0].body.ends_with("… [100 more characters]"));
        let kept: News = serde_json::from_value(serde_json::to_value(&news).unwrap()).unwrap();
        assert_eq!(kept, news);
        // A wait on the checks of one that conflicts hears of it each time; the watcher of tasks in review doesn't.
        assert_eq!(compare(Some(&told), &pr, &ALWAYS, true).news.unwrap().0.events, ["conflicts"]);
        assert!(compare(Some(&told), &pr, &ALWAYS, false).news.is_none());
        pr.mergeable = "unknown".into();
        assert!(compare(Some(&told), &pr, &ALWAYS, false).quiet.conflicting);
        pr.mergeable = "mergeable".into();
        assert!(!compare(Some(&told), &pr, &ALWAYS, false).quiet.conflicting);
        pr.head = "def".into();
        assert_eq!(compare(Some(&told), &pr, &EVENTS, true).news.unwrap().0.events, ["checks_failed"], "of another commit");
    }

    #[test]
    fn further_review_threads_are_added() {
        let mut v = answer(json!([]));
        assert_eq!(next_threads(&v).as_deref(), Some("p2"));
        let thread = json!({"path": "a.rs", "comments": {"nodes": [{"id": "t1", "originalLine": 4}]}});
        let page = json!({"data": {"repository": {"pullRequest": {"reviewThreads": {"nodes": [thread], "pageInfo": {"hasNextPage": false}}}}}});
        add_threads(&mut v, &page).unwrap();
        assert_eq!(next_threads(&v), None);
        let r = parse_pr(&v).unwrap().remarks.into_iter().find(|r| r.id == "t1").unwrap();
        assert_eq!((r.path.as_deref(), r.line, r.kind), (Some("a.rs"), Some(4), "review_comment"));
        assert_eq!(add_threads(&mut v, &json!({"errors": [{"message": "gone"}]})).unwrap_err(), "gone");
    }
}
