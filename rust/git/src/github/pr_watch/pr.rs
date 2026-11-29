//! A pull request as one read finds it (apps/server/src/github/prWatch/pr.ts): the GraphQL query and its answer read
//! leniently (`QUERY`, [`parse_pr`], [`checks_of`]), how its checks stand, and what in it is news to an agent that was
//! told `seen` ([`compare`]). Plain functions. News is a JSON object built in the TypeScript's key order, as it is
//! stored on a wait and returned to the agent.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// What can end a wait on a pull request, besides its being merged or closed.
pub const EVENTS: [&str; 4] = ["checks_failed", "checks_passed", "comments", "conflicts"];

/// What every wait on a pull request ends on, whatever `pull_request_events` names (HA-300).
pub const ALWAYS: [&str; 3] = ["checks_failed", "checks_passed", "conflicts"];

/// The most comments a wait lists, and how much of each one's text.
pub const LISTED: usize = 20;
pub const BODY_MAX: usize = 800;

/// How many comment ids are kept as seen, besides those the latest read still sees.
pub const SEEN_MAX: usize = 2000;

/// The most pages of review threads (100 each) a read goes through.
pub const THREAD_PAGES: usize = 10;

fn threads_field(args: &str) -> String {
    format!(
        "reviewThreads(first: 100{args}) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ path comments(last: 20) {{ nodes {{ id author {{ __typename login }} authorAssociation body url createdAt path line originalLine }} }} }} }}"
    )
}

const CHECKS_FIELDS: &str = "commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) { nodes {
        __typename
        ... on CheckRun { databaseId name status conclusion detailsUrl isRequired(pullRequestNumber: $number) checkSuite { databaseId status workflowRun { workflow { name } } } }
        ... on StatusContext { context state targetUrl createdAt isRequired(pullRequestNumber: $number) }
      } } } } } }";

/// The fields of a pull request that [`checks_of`] reads (with `headRefOid`), for another query whose pull request's
/// number is `$number`.
pub fn checks_query() -> String {
    format!("headRefOid {CHECKS_FIELDS}")
}

/// The query a read makes: the pull request's state, its head commit's checks, and its latest comments, reviews and
/// review comments, with who's asking (`viewer`).
pub fn query() -> String {
    format!(
        "query($owner: String!, $name: String!, $number: Int!) {{
  viewer {{ login }}
  repository(owner: $owner, name: $name) {{
    pullRequest(number: $number) {{
      url number title state isDraft baseRefName headRefOid mergeable mergeStateStatus reviewDecision
      {CHECKS_FIELDS}
      comments(last: 50) {{ nodes {{ id author {{ __typename login }} authorAssociation body url createdAt }} }}
      reviews(last: 50) {{ nodes {{ id author {{ __typename login }} authorAssociation state body url submittedAt }} }}
      {}
    }}
  }}
}}",
        threads_field("")
    )
}

/// The query for the review threads after the first page's.
pub fn threads_query() -> String {
    format!(
        "query($owner: String!, $name: String!, $number: Int!, $after: String!) {{
  repository(owner: $owner, name: $name) {{
    pullRequest(number: $number) {{
      {}
    }}
  }}
}}",
        threads_field(", after: $after")
    )
}

// ---- reading an answer leniently -----------------------------------------------------------------------------

static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

/// `v` if it's an object, else an empty one.
pub fn obj(v: Option<&Value>) -> &Map<String, Value> {
    match v {
        Some(Value::Object(o)) => o,
        _ => &EMPTY,
    }
}

/// `v` if it's an object, else None.
pub fn obj_or_null(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

fn arr(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::Array(a)) => a,
        _ => &[],
    }
}

fn str_(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn lower(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_lowercase)
}

/// A non-negative integer (`Number.isInteger(v) && v >= 0`).
fn u64_(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_number()?;
    if let Some(i) = n.as_i64() {
        return (i >= 0).then_some(i);
    }
    if n.is_u64() {
        return n.as_u64().map(|u| u as i64);
    }
    let f = n.as_f64()?;
    (f.fract() == 0.0 && f >= 0.0).then_some(f as i64)
}

fn nodes(v: Option<&Value>) -> &[Value] {
    arr(obj(v).get("nodes"))
}

/// One step of a path: a key, or an index.
pub enum Step<'a> {
    Key(&'a str),
    Index(usize),
}

/// `v.a.b…`, leniently.
pub fn at<'a>(v: Option<&'a Value>, path: &[Step<'_>]) -> Option<&'a Value> {
    let mut x = v;
    for s in path {
        x = match s {
            Step::Key(k) => obj(x).get(*k),
            Step::Index(i) => arr(x).get(*i),
        };
    }
    x
}

fn keys<'a>(v: Option<&'a Value>, path: &[&str]) -> Option<&'a Value> {
    let steps: Vec<Step<'_>> = path.iter().map(|k| Step::Key(k)).collect();
    at(v, &steps)
}

// ---- checks --------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// One run of it: a check run's id, or a status's context and time.
    pub key: String,
    pub name: String,
    pub state: CheckState,
    /// How it ended (`failure`, `cancelled`…), or its status while it runs.
    pub conclusion: String,
    pub url: Option<String>,
    pub required: bool,
    /// The GitHub Actions job it is (a check run's id is its job's), whose log can be read.
    pub job: Option<i64>,
}

const FAILED: [&str; 5] = [
    "failure",
    "cancelled",
    "timed_out",
    "action_required",
    "startup_failure",
];

/// `String(v)` of a number or a string id.
fn id_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::Number(n)) if u64_(v).is_some() => super::super::js::number(n),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// The checks of a pull request read with `CHECKS`.
pub fn checks_of(pr: Option<&Value>) -> Vec<Check> {
    let mut checks = Vec::new();
    // The workflow runs (check suites) that haven't ended, by id, in the order first seen.
    let mut running: Vec<(String, (String, String, bool))> = Vec::new();
    let contexts = at(
        pr,
        &[
            Step::Key("commits"),
            Step::Key("nodes"),
            Step::Index(0),
            Step::Key("commit"),
            Step::Key("statusCheckRollup"),
            Step::Key("contexts"),
            Step::Key("nodes"),
        ],
    );
    for node in arr(contexts) {
        let c = obj(Some(node));
        let required = c.get("isRequired") == Some(&Value::Bool(true));
        match c.get("__typename").and_then(Value::as_str) {
            Some("CheckRun") => {
                let status = lower(c.get("status")).unwrap_or_default();
                let conclusion = lower(c.get("conclusion")).unwrap_or_default();
                let state = if status != "completed" {
                    CheckState::Pending
                } else if FAILED.contains(&conclusion.as_str()) {
                    CheckState::Failed
                } else {
                    CheckState::Passed
                };
                let mut name = str_(c.get("name")).unwrap_or_else(|| "check".into());
                let suite = obj(c.get("checkSuite"));
                let workflow = str_(keys(suite.get("workflowRun"), &["workflow", "name"]));
                if let Some(w) = workflow.as_deref().filter(|w| !w.is_empty()) {
                    name = format!("{w} / {name}");
                }
                let id = id_text(c.get("databaseId"));
                let has_run = obj_or_null(suite.get("workflowRun")).is_some();
                let digits = id.strip_prefix('+').unwrap_or(&id);
                let job =
                    (has_run && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                        .then(|| digits.parse::<f64>().map(|f| f as i64).ok())
                        .flatten();
                checks.push(Check {
                    key: format!("run:{id}"),
                    name,
                    state,
                    conclusion: if state == CheckState::Pending {
                        status
                    } else {
                        conclusion
                    },
                    url: str_(c.get("detailsUrl")),
                    required,
                    job,
                });
                let suite_status = lower(suite.get("status"));
                let key = match suite.get("databaseId") {
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(Value::Number(n)) => Some(super::super::js::number(n)),
                    _ => None,
                };
                if let (true, Some(key), Some(st)) = (has_run, key, suite_status)
                    && st != "completed"
                {
                    let w = workflow
                        .filter(|w| !w.is_empty())
                        .unwrap_or_else(|| "workflow".into());
                    let pending = state == CheckState::Pending;
                    match running.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, was)) => *was = (w, st, was.2 || pending),
                        None => running.push((key, (w, st, pending))),
                    }
                }
            }
            Some("StatusContext") => {
                let status = lower(c.get("state")).unwrap_or_default();
                let state = match status.as_str() {
                    "success" => CheckState::Passed,
                    "failure" | "error" => CheckState::Failed,
                    _ => CheckState::Pending,
                };
                let name = str_(c.get("context")).unwrap_or_else(|| "status".into());
                checks.push(Check {
                    key: format!(
                        "status:{name}:{}",
                        str_(c.get("createdAt")).unwrap_or_default()
                    ),
                    name,
                    state,
                    conclusion: status,
                    url: str_(c.get("targetUrl")),
                    required,
                    job: None,
                });
            }
            _ => {}
        }
    }
    // A workflow run makes a job's check only once the jobs it `needs` have ended: until the run ends, it's pending.
    for (id, (workflow, status, pending)) in running {
        if !pending {
            checks.push(Check {
                key: format!("suite:{id}"),
                name: format!("{workflow} / jobs still to start"),
                state: CheckState::Pending,
                conclusion: status,
                url: None,
                required: false,
                job: None,
            });
        }
    }
    checks
}

/// Whether the checks that have to pass did: the required ones, or all of them if none is.
pub fn passed(checks: &[Check]) -> bool {
    let required: Vec<&Check> = checks.iter().filter(|c| c.required).collect();
    let gate: Vec<&Check> = if required.is_empty() {
        checks.iter().collect()
    } else {
        required
    };
    !gate.is_empty() && gate.iter().all(|c| c.state == CheckState::Passed)
}

/// How `checks` stand: `none`, `failed`, `passed` or `pending`.
pub fn outcome(checks: &[Check]) -> &'static str {
    if checks.is_empty() {
        "none"
    } else if checks.iter().any(|c| c.state == CheckState::Failed) {
        "failed"
    } else if passed(checks) {
        "passed"
    } else {
        "pending"
    }
}

// ---- the pull request ----------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemarkKind {
    Comment,
    Review,
    ReviewComment,
}

impl RemarkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RemarkKind::Comment => "comment",
            RemarkKind::Review => "review",
            RemarkKind::ReviewComment => "review_comment",
        }
    }
}

/// A comment, review or review comment.
#[derive(Debug, Clone, PartialEq)]
pub struct Remark {
    pub id: String,
    pub author: Option<String>,
    /// Whether a GitHub App (a bot) wrote it.
    pub bot: bool,
    /// Its author's association with the repository, lowercase.
    pub association: Option<String>,
    pub kind: RemarkKind,
    pub review_state: Option<String>,
    pub path: Option<String>,
    pub line: Option<i64>,
    pub body: String,
    pub url: Option<String>,
    pub at: Option<String>,
}

/// Whether its author can push to the repository: only their comments wake an agent whose task is in review.
pub fn by_maintainer(r: &Remark) -> bool {
    matches!(
        r.association.as_deref(),
        Some("owner" | "member" | "collaborator")
    )
}

/// A review that only says it commented, whose comments say what it did.
fn is_bare_review(r: &Remark) -> bool {
    r.kind == RemarkKind::Review
        && r.review_state.as_deref() == Some("commented")
        && super::super::js::js_trim(&r.body).is_empty()
}

/// A pull request as a read found it.
#[derive(Debug, Clone, PartialEq)]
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
    /// mergeable, conflicting or unknown.
    pub mergeable: String,
    pub merge_state: Option<String>,
    pub review_decision: Option<String>,
    pub checks: Vec<Check>,
    pub remarks: Vec<Remark>,
}

/// GitHub's errors in an answer, or `otherwise`.
pub fn errors_of(v: Option<&Value>, otherwise: &str) -> String {
    let messages: Vec<String> = arr(obj(v).get("errors"))
        .iter()
        .filter_map(|e| str_(obj(Some(e)).get("message")))
        .collect();
    if messages.is_empty() {
        otherwise.to_owned()
    } else {
        messages.join("; ")
    }
}

/// A pull request from the query's answer, or GitHub's errors if it has none.
pub fn parse_pr(v: &Value) -> Result<Pr, String> {
    let Some(pr) = obj_or_null(keys(Some(v), &["data", "repository", "pullRequest"])) else {
        return Err(errors_of(Some(v), "GitHub didn't return the pull request"));
    };
    let mut remarks: Vec<Remark> = Vec::new();
    let remark = |n: &Map<String, Value>, kind: RemarkKind| Remark {
        id: str_(n.get("id")).unwrap_or_default(),
        author: str_(keys(n.get("author"), &["login"])),
        bot: keys(n.get("author"), &["__typename"]) == Some(&json!("Bot")),
        association: lower(n.get("authorAssociation")),
        kind,
        review_state: None,
        path: None,
        line: None,
        body: str_(n.get("body")).unwrap_or_default(),
        url: str_(n.get("url")),
        at: str_(n.get("createdAt")),
    };
    for n in nodes(pr.get("comments")) {
        remarks.push(remark(obj(Some(n)), RemarkKind::Comment));
    }
    for node in nodes(pr.get("reviews")) {
        let n = obj(Some(node));
        // A review being written is its author's own.
        if n.get("state") == Some(&json!("PENDING")) {
            continue;
        }
        remarks.push(Remark {
            review_state: lower(n.get("state")),
            at: str_(n.get("submittedAt")),
            ..remark(n, RemarkKind::Review)
        });
    }
    for thread in nodes(pr.get("reviewThreads")) {
        let t = obj(Some(thread));
        for node in nodes(t.get("comments")) {
            let n = obj(Some(node));
            remarks.push(Remark {
                path: str_(n.get("path")).or_else(|| str_(t.get("path"))),
                line: u64_(n.get("line")).or_else(|| u64_(n.get("originalLine"))),
                ..remark(n, RemarkKind::ReviewComment)
            });
        }
    }
    let mut kept: Vec<Remark> = remarks.into_iter().filter(|r| !r.id.is_empty()).collect();
    // A stable sort by time, the ones without first (JavaScript's `<` on strings: UTF-16 code units).
    kept.sort_by(|a, b| match (&a.at, &b.at) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Less,
        (_, None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.encode_utf16().cmp(y.encode_utf16()),
    });
    Ok(Pr {
        viewer: str_(keys(Some(v), &["data", "viewer", "login"])).unwrap_or_default(),
        url: str_(pr.get("url")).unwrap_or_default(),
        number: u64_(pr.get("number")).unwrap_or(0),
        title: str_(pr.get("title")).unwrap_or_default(),
        state: lower(pr.get("state")).unwrap_or_else(|| "open".into()),
        draft: pr.get("isDraft") == Some(&Value::Bool(true)),
        base: str_(pr.get("baseRefName")).unwrap_or_default(),
        head: str_(pr.get("headRefOid")).unwrap_or_default(),
        mergeable: lower(pr.get("mergeable")).unwrap_or_else(|| "unknown".into()),
        merge_state: lower(pr.get("mergeStateStatus")),
        review_decision: lower(pr.get("reviewDecision")),
        checks: checks_of(Some(&Value::Object(pr.clone()))),
        remarks: kept,
    })
}

/// The cursor of the next page of an answer's review threads, if it has one.
pub fn next_threads(v: &Value) -> Option<String> {
    let info = obj(keys(
        Some(v),
        &[
            "data",
            "repository",
            "pullRequest",
            "reviewThreads",
            "pageInfo",
        ],
    ));
    if info.get("hasNextPage") == Some(&Value::Bool(true)) {
        str_(info.get("endCursor"))
    } else {
        None
    }
}

/// An answer with the review threads of `page` (a `THREADS` answer) added to its own, or why the page has none.
pub fn with_threads(v: &Value, page: &Value) -> Result<Value, String> {
    let more = obj(keys(
        Some(page),
        &["data", "repository", "pullRequest", "reviewThreads"],
    ));
    let Some(Value::Array(more_nodes)) = more.get("nodes") else {
        return Err(match parse_pr(page) {
            Err(e) => e,
            Ok(_) => "GitHub didn't return the pull request's review threads".into(),
        });
    };
    let mut out = obj(Some(v)).clone();
    let mut data = obj(out.get("data")).clone();
    let mut repository = obj(data.get("repository")).clone();
    let mut pr = obj(repository.get("pullRequest")).clone();
    let mut threads = obj(pr.get("reviewThreads")).clone();
    let mut all: Vec<Value> = arr(threads.get("nodes")).to_vec();
    all.extend(more_nodes.iter().cloned());
    threads.insert("nodes".into(), Value::Array(all));
    threads.insert(
        "pageInfo".into(),
        more.get("pageInfo").cloned().unwrap_or(Value::Null),
    );
    pr.insert("reviewThreads".into(), Value::Object(threads));
    repository.insert("pullRequest".into(), Value::Object(pr));
    data.insert("repository".into(), Value::Object(repository));
    out.insert("data".into(), Value::Object(data));
    Ok(Value::Object(out))
}

// ---- what the agent has been told ----------------------------------------------------------------------------

/// What the agent has been told about a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// The head commit whose checks it was told about.
    pub head: Option<String>,
    /// That commit's failed checks it was told of (see `Check::key`).
    pub failed: Vec<String>,
    /// Whether it was told that commit's checks passed.
    pub passed: bool,
    /// The comments and reviews it has seen (ids), the latest last.
    pub remarks: Vec<String>,
    /// Whether it was told the pull request conflicts with its base (and it still does).
    pub conflicting: bool,
}

// ---- news ----------------------------------------------------------------------------------------------------

/// The failed checks, as the news lists them.
pub fn failed_news(checks: &[Check]) -> Vec<Value> {
    checks
        .iter()
        .filter(|c| c.state == CheckState::Failed)
        .map(|c| json!({ "conclusion": c.conclusion, "name": c.name, "required": c.required, "url": c.url }))
        .collect()
}

/// The pull request's state, for the agent (`PrSummary`): what the last read found.
pub fn summary(pr: &Pr) -> Value {
    json!({
        "base_branch": pr.base,
        "checks": {
            "failed": failed_news(&pr.checks),
            "outcome": outcome(&pr.checks),
            "passed": pr.checks.iter().filter(|c| c.state == CheckState::Passed).count(),
            "pending": pr.checks.iter().filter(|c| c.state == CheckState::Pending).map(|c| c.name.clone()).collect::<Vec<_>>(),
            "required_checks": pr.checks.iter().any(|c| c.required),
        },
        "draft": pr.draft,
        "head": pr.head,
        "merge_state": pr.merge_state,
        "mergeable": pr.mergeable,
        "number": pr.number,
        "review_decision": pr.review_decision,
        "state": pr.state,
        "title": pr.title,
        "url": pr.url,
    })
}

/// A comment's text without HTML comments (bots' metadata), and cut short if it's long.
pub fn trimmed(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some(i) = rest.find("<!--") {
        text.push_str(&rest[..i]);
        rest = match rest[i..].find("-->") {
            Some(j) => &rest[i + j + 3..],
            None => "",
        };
    }
    text.push_str(rest);
    let chars: Vec<char> = super::super::js::js_trim(&text).chars().collect();
    if chars.len() > BODY_MAX {
        let head: String = chars[..BODY_MAX].iter().collect();
        return format!("{head}… [{} more characters]", chars.len() - BODY_MAX);
    }
    chars.into_iter().collect()
}

/// A comment for the agent, its text trimmed.
fn remark_news(r: &Remark) -> Value {
    let mut o = Map::new();
    o.insert("at".into(), json!(r.at));
    o.insert("author".into(), json!(r.author));
    o.insert("body".into(), json!(trimmed(&r.body)));
    o.insert("kind".into(), json!(r.kind.as_str()));
    o.insert("url".into(), json!(r.url));
    if let Some(a) = &r.association {
        o.insert("author_association".into(), json!(a));
    }
    if let Some(s) = &r.review_state {
        o.insert("review_state".into(), json!(s));
    }
    if let Some(p) = &r.path {
        o.insert("path".into(), json!(p));
        o.insert("line".into(), json!(r.line));
    }
    Value::Object(o)
}

fn is_own(pr: &Pr, r: &Remark) -> bool {
    r.author
        .as_deref()
        .is_some_and(|a| !pr.viewer.is_empty() && a.to_lowercase() == pr.viewer.to_lowercase())
}

/// News found, with what the agent will have been told once it gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub news: Value,
    pub told: Seen,
}

/// What [`compare`] found: what to keep as seen now, and the news, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Compared {
    pub quiet: Seen,
    pub news: Option<Found>,
}

/// What's news in `pr` to an agent that was told `seen` (None for its first wait on it), of `events`: what to store as
/// seen meanwhile (its own comments, a conflict that's gone), and the news, if any, with what it will have been told
/// once it gets it. `waiting` for a `wait`, which a conflict also ends when it wants checks and none is running.
pub fn compare<S: AsRef<str>>(
    seen: Option<&Seen>,
    pr: &Pr,
    events: &[S],
    waiting: bool,
) -> Compared {
    let wants = |e: &str| events.iter().any(|x| x.as_ref() == e);
    let first = seen.is_none();
    let nothing = Seen::default();
    let base = seen.unwrap_or(&nothing);
    let mut quiet_remarks = base.remarks.clone();
    // Never news: the agent's own comments, those from before its first wait, and reviews that only say their
    // comments were made.
    for r in &pr.remarks {
        if (first || is_own(pr, r) || is_bare_review(r)) && !quiet_remarks.contains(&r.id) {
            quiet_remarks.push(r.id.clone());
        }
    }
    // Unknown while GitHub works it out (after a push): only a clean answer ends a conflict.
    let conflicting = match pr.mergeable.as_str() {
        "conflicting" => Some(true),
        "mergeable" => Some(false),
        _ => None,
    };
    // Over SEEN_MAX, the oldest ids that this read doesn't see go: one it sees would be news again.
    let visible: Vec<&str> = pr.remarks.iter().map(|r| r.id.as_str()).collect();
    let trim = |remarks: Vec<String>| -> Vec<String> {
        let mut extra = remarks.len().saturating_sub(SEEN_MAX);
        remarks
            .into_iter()
            .filter(|id| {
                let drop = extra > 0 && !visible.contains(&id.as_str());
                if drop {
                    extra -= 1;
                }
                !drop
            })
            .collect()
    };
    let quiet = Seen {
        remarks: trim(quiet_remarks),
        conflicting: if conflicting == Some(false) {
            false
        } else {
            base.conflicting
        },
        ..base.clone()
    };

    let mut told = quiet.clone();
    let mut found: Vec<&str> = Vec::new();
    let same_head = quiet.head.as_deref() == Some(pr.head.as_str());
    let mut failed: Vec<String> = if same_head {
        quiet.failed.clone()
    } else {
        vec![]
    };
    let mut was_passed = same_head && quiet.passed;
    let new_failed: Vec<&Check> = pr
        .checks
        .iter()
        .filter(|c| c.state == CheckState::Failed && !failed.contains(&c.key))
        .collect();
    let mut checks_news = false;
    if wants("checks_failed") && !new_failed.is_empty() {
        found.push("checks_failed");
        failed.extend(new_failed.iter().map(|c| c.key.clone()));
        checks_news = true;
    }
    if wants("checks_passed") && passed(&pr.checks) && !was_passed {
        found.push("checks_passed");
        was_passed = true;
        checks_news = true;
    }
    if checks_news {
        told = Seen {
            head: Some(pr.head.clone()),
            failed,
            passed: was_passed,
            ..told
        };
    }
    let new_remarks: Vec<&Remark> = pr
        .remarks
        .iter()
        .filter(|r| !quiet.remarks.contains(&r.id))
        .collect();
    if wants("comments") && !new_remarks.is_empty() {
        found.push("comments");
        let mut all = told.remarks.clone();
        all.extend(new_remarks.iter().map(|r| r.id.clone()));
        told.remarks = trim(all);
    }
    if wants("conflicts") && conflicting == Some(true) && !quiet.conflicting {
        found.push("conflicts");
        told.conflicting = true;
    } else if waiting
        && (wants("checks_failed") || wants("checks_passed"))
        && conflicting == Some(true)
        && found.is_empty()
        && !pr.checks.iter().any(|c| c.state == CheckState::Pending)
    {
        // GitHub doesn't run `pull_request` workflows on a pull request that conflicts with its base, so a wait on
        // checks with none of them running would never end (HA-287). Not counted as told.
        found.push("conflicts");
    }
    if pr.state == "merged" || pr.state == "closed" {
        found.push(if pr.state == "merged" {
            "merged"
        } else {
            "closed"
        });
    }
    if found.is_empty() {
        return Compared { quiet, news: None };
    }
    let Value::Object(mut news) = summary(pr) else {
        unreachable!()
    };
    news.insert("events".into(), json!(found));
    if found.contains(&"comments") {
        news.insert(
            "comments".into(),
            Value::Array(
                new_remarks
                    .iter()
                    .take(LISTED)
                    .map(|r| remark_news(r))
                    .collect(),
            ),
        );
        if new_remarks.len() > LISTED {
            news.insert("more_comments".into(), json!(new_remarks.len() - LISTED));
        }
    }
    Compared {
        quiet,
        news: Some(Found {
            news: Value::Object(news),
            told,
        }),
    }
}

/// The news for a wait whose pull request couldn't be read `times` times in a row.
pub fn unreadable(label: &str, number: i64, url: &str, times: usize, error: &str) -> Value {
    json!({
        "error": format!("{label} couldn't be read {times} times in a row: {error}"),
        "events": ["unreadable"],
        "number": number,
        "url": url,
    })
}

/// What the tool tells the agent about `news` (a stored wait's) on its pull request.
pub fn note(news: &Value) -> String {
    match serde_json::from_value::<huntaway_prompts::texts::pull_requests::NewsFacts>(news.clone())
    {
        Ok(n) => huntaway_prompts::texts::pull_requests::pr_note(&n),
        Err(_) => "There's news about your pull request (see pull_request).".into(),
    }
}
