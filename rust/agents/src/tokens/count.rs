//! What a run used, counted from its output once it has ended (agents/tokens/count.ts; huntaway's agent/tokens.ts,
//! `count_claude` and `count_codex`): plain functions of the run's lines and of what the task's earlier runs had
//! reached. The algorithm is the old one, step for step; [`super::Tokens`] reads the files and keeps the result.
//!
//! - Claude Code's `result` at the end of each turn has `modelUsage`: the session's totals for each model so far, its
//!   subagents' included, which go on over the runs that resume the session, so a run used what they went up by: from
//!   its task's latest earlier run in the session, or from nothing in a new session or one whose totals went down.
//!   Requests after a run's last `result` are counted from their own messages ([`ClaudeCounter`]).
//! - Codex's `thread/tokenUsage/updated` has each thread's totals and its latest request's (`last`); a thread whose
//!   earlier totals aren't known, or that went down (rolled back), adds just its latest request.
//! - An ACP agent's run (HE-69) writes Codex's lines, its session as the one thread ([`count_acp`]).

use std::collections::BTreeMap;

use serde_json::Value;

use super::counts::{ByModel, Counts, field, int};

/// What a run used, by model, and the totals its agent's session (`session`) or threads had reached.
#[derive(Debug, Clone, PartialEq)]
pub struct Counted {
    /// `claude`, `codex` or `acp`.
    pub runtime: String,
    pub models: ByModel,
    pub session: Option<String>,
    pub snapshot: ByModel,
    /// The part of `snapshot` a Claude Code run's requests after its last `result` add, counted from their own usage.
    pub tail: ByModel,
    /// Some of it is a guess.
    pub estimated: bool,
}

impl Counted {
    pub fn new(runtime: &str) -> Counted {
        Counted {
            runtime: runtime.into(),
            models: ByModel::new(),
            session: None,
            snapshot: ByModel::new(),
            tail: ByModel::new(),
            estimated: false,
        }
    }
}

/// The totals a run's agent started from: its task's latest earlier counted run's, and the part of them that run's
/// requests after its last `result` add.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    pub totals: ByModel,
    pub tail: ByModel,
}

/// The totals the task's latest earlier counted run had reached for session (or thread) `key`.
pub type Earlier<'a> = &'a dyn Fn(&str) -> Option<Before>;

fn parse(line: &str) -> Option<Value> {
    huntaway_store::json_text::from_str(line).ok()
}

fn is_map(v: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    v?.as_object()
}

fn at<'a>(m: &'a mut ByModel, k: &str) -> &'a mut Counts {
    m.entry(k.to_owned()).or_default()
}

/// One Claude Code request's usage, from an `assistant` message: its id, its model and what it used.
fn request_usage(v: &Value) -> Option<(String, String, Counts)> {
    let m = field(Some(v), "message");
    let model = field(m, "model")?.as_str()?;
    if model.starts_with('<') {
        return None;
    }
    let id = field(m, "id")?.as_str()?;
    let u = field(m, "usage");
    let creation = field(u, "cache_creation");
    let c = Counts {
        input: int(field(u, "input_tokens")),
        output: int(field(u, "output_tokens")),
        cache_read: int(field(u, "cache_read_input_tokens")),
        cache_write: int(field(u, "cache_creation_input_tokens")),
        cache_write_1h: int(field(creation, "ephemeral_1h_input_tokens")),
        cache_write_5m: int(field(creation, "ephemeral_5m_input_tokens")),
        ..Counts::default()
    };
    Some((id.into(), model.into(), c))
}

/// Requests by message id, with their model (ordered by id, as `finishRequests` sorts them).
type Requests = BTreeMap<String, (String, Counts)>;

/// Adds the request an `assistant` message is of, each request once, with the most output any of its messages says.
fn add_request(requests: &mut Requests, v: Option<&Value>) {
    let Some(v) = v else { return };
    if field(Some(v), "type").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    let Some((id, model, c)) = request_usage(v) else {
        return;
    };
    match requests.get_mut(&id) {
        Some(have) => have.1.output = have.1.output.max(c.output),
        None => {
            requests.insert(id, (model, c));
        }
    }
}

/// `requests` without those that used nothing.
fn finish_requests(mut requests: Requests) -> Requests {
    requests.retain(|_, (_, c)| c.total() > 0.0);
    requests
}

/// Whether Claude Code didn't keep an earlier run's tail in a session's `totals`, which go on from both the totals with
/// it and those without it: which of them the requests the run made before its first result are closer to having fed
/// in, on the models the tail used. A guess (`estimated`) unless one is exact.
fn tail_was_lost(
    totals: &ByModel,
    with_tail: &ByModel,
    without: &ByModel,
    made: &Requests,
    out: &mut Counted,
) -> bool {
    let tail_models: Vec<&String> = with_tail
        .keys()
        .filter(|m| match (without.get(*m), with_tail.get(*m)) {
            (Some(w), Some(t)) => !w.same(t),
            _ => true,
        })
        .collect();
    let zero = Counts::default();
    let fed_since = |from: &ByModel| -> f64 {
        tail_models
            .iter()
            .map(|m| {
                totals
                    .get(*m)
                    .unwrap_or(&zero)
                    .minus(from.get(*m).unwrap_or(&zero))
                    .fed()
            })
            .sum()
    };
    let from_with = fed_since(with_tail);
    let from_without = fed_since(without);
    let mut f = 0.0;
    for (m, c) in made.values() {
        if tail_models.contains(&m) {
            f += c.fed();
        }
    }
    if f != from_with && f != from_without {
        out.estimated = true;
    }
    (from_without - f).abs() < (from_with - f).abs()
}

/// Whether a line can matter to [`count_claude`]: the others are skipped unread.
pub fn claude_line_counts(line: &str) -> bool {
    line.contains("\"assistant\"") || line.contains("\"result\"") || line.contains("\"init\"")
}

/// What a Claude Code run used, from its output's lines (see [`ClaudeCounter`]).
pub fn count_claude<'s>(lines: impl IntoIterator<Item = &'s str>, earlier: Earlier) -> Counted {
    let mut counter = ClaudeCounter::new(earlier);
    for line in lines {
        counter.line(line);
    }
    counter.done()
}

/// [`count_claude`] a line at a time, so a run's output needn't be in memory: of the messages since the latest result,
/// only their requests' usage is kept (HE-104).
///
/// Requests after the run's last `result` aren't in any totals: they're counted from their `assistant` messages' own
/// usage, each request once, subagents' included, and estimated. They go in the session's totals too, as `tail`: a
/// run that resumes the session goes on from the totals with them, or else from the totals without them; when its
/// totals go on from both, its own requests before its first result say which. A run with no result at all goes on
/// from its earlier run's totals, and its tail adds to that run's.
pub struct ClaudeCounter<'e> {
    earlier: Earlier<'e>,
    out: Counted,
    session: Option<String>,
    base_session: Option<String>,
    have_base: bool,
    without_tail: Option<ByModel>,
    since: Requests,
}

impl<'e> ClaudeCounter<'e> {
    pub fn new(earlier: Earlier<'e>) -> ClaudeCounter<'e> {
        ClaudeCounter {
            earlier,
            out: Counted::new("claude"),
            session: None,
            base_session: None,
            have_base: false,
            without_tail: None,
            since: Requests::new(),
        }
    }

    pub fn line(&mut self, text: &str) {
        let assistant = text.contains("\"assistant\"");
        let other = text.contains("\"result\"") || text.contains("\"init\"");
        if !other {
            if assistant {
                add_request(&mut self.since, parse(text).as_ref());
            }
            return;
        }
        let Some(v) = parse(text) else { return };
        let ty = field(Some(&v), "type").and_then(Value::as_str);
        if ty == Some("assistant") {
            add_request(&mut self.since, Some(&v));
            return;
        }
        if ty == Some("system")
            && field(Some(&v), "subtype").and_then(Value::as_str) == Some("init")
        {
            if let Some(id) = field(Some(&v), "session_id").and_then(Value::as_str) {
                self.session = Some(id.into());
            }
            return;
        }
        if ty != Some("result") {
            return;
        }
        let Some(usage) = is_map(field(Some(&v), "modelUsage")) else {
            return;
        };
        if usage.is_empty() {
            return;
        }
        let made = finish_requests(std::mem::take(&mut self.since));
        let sid = match field(Some(&v), "session_id").and_then(Value::as_str) {
            Some(s) => Some(s.to_owned()),
            None => self.session.clone(),
        };
        if !self.have_base || self.base_session != sid {
            let before = sid
                .as_deref()
                .and_then(|s| (self.earlier)(s))
                .unwrap_or_default();
            if !before.tail.is_empty() {
                let mut t = before.totals.clone();
                for (m, tail) in &before.tail {
                    if let Some(have) = t.get(m) {
                        let less = have.minus(tail);
                        t.insert(m.clone(), less);
                    }
                }
                // A model only the tail used isn't in totals that don't have it.
                t.retain(|_, c| c.total() > 0.0);
                self.without_tail = Some(t);
            } else {
                self.without_tail = None;
            }
            self.out.snapshot = before.totals.clone();
            self.base_session = sid.clone();
            self.have_base = true;
        }
        let totals: ByModel = usage
            .iter()
            .map(|(m, u)| (m.clone(), Counts::from_claude(u)))
            .collect();
        let covered = |before: &ByModel| {
            before
                .iter()
                .all(|(m, b)| totals.get(m).is_some_and(|now| now.covers(b)))
        };
        let t = self.without_tail.take();
        let lost = match &t {
            Some(t) if covered(t) => {
                let snap = self.out.snapshot.clone();
                !covered(&snap) || tail_was_lost(&totals, &snap, t, &made, &mut self.out)
            }
            _ => false,
        };
        if lost {
            // Claude Code didn't keep the earlier run's tail.
            self.out.snapshot = t.unwrap_or_default();
        } else if !covered(&self.out.snapshot) {
            // Counting started again: a model it had is gone, or went down.
            self.out.snapshot = ByModel::new();
        }
        for (model, n) in &totals {
            let from = self.out.snapshot.get(model).copied().unwrap_or_default();
            at(&mut self.out.models, model).add(&n.minus(&from));
        }
        self.out.snapshot = totals;
        self.out.session = sid;
    }

    pub fn done(mut self) -> Counted {
        let requests = finish_requests(std::mem::take(&mut self.since));
        let out = &mut self.out;
        if !requests.is_empty() && !self.have_base {
            let before = self.session.as_deref().and_then(|s| (self.earlier)(s));
            if let Some(before) = before {
                out.snapshot = before.totals;
                out.tail = before.tail;
            }
            out.session = self.session.clone();
        }
        for (model, c) in requests.values() {
            out.estimated = true;
            at(&mut out.models, model).add(c);
            at(&mut out.snapshot, model).add(c);
            at(&mut out.tail, model).add(c);
        }
        out.models.retain(|_, c| c.total() > 0.0 || c.cost > 0.0);
        self.out
    }
}

/// Whether a line can matter to [`count_codex`]: the others are skipped unread.
pub fn codex_line_counts(line: &str) -> bool {
    line.contains("collabAgentToolCall")
        || line.contains("subAgentActivity")
        || line.contains("thread/tokenUsage/updated")
        || line.contains("huntaway/model")
}

/// The model a subagent's thread was started with, if it says one.
fn started(m: Option<&Value>) -> Option<String> {
    m.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// What a Codex run used, from its output's lines, with `run_model` unless the output names it. A subagent's thread
/// counts towards the model it was started with, if its start says, else the run's.
pub fn count_codex<'s>(
    lines: impl IntoIterator<Item = &'s str>,
    run_model: &str,
    earlier: Earlier,
) -> Counted {
    let mut out = Counted::new("codex");
    let mut model = run_model.to_owned();
    let mut models: BTreeMap<String, String> = BTreeMap::new();
    let mut used: Vec<(String, Counts)> = vec![];
    let empty = Value::Object(Default::default());
    for line in lines {
        if !codex_line_counts(line) {
            continue;
        }
        let Some(v) = parse(line) else { continue };
        let p = field(Some(&v), "params").unwrap_or(&empty);
        let method = field(Some(&v), "method").and_then(Value::as_str);
        if method == Some("huntaway/model") {
            if let Some(m) = field(Some(p), "model").and_then(Value::as_str)
                && !m.is_empty()
            {
                model = m.into();
            }
            continue;
        }
        let item = field(Some(p), "item").unwrap_or(&empty);
        let item_type = field(Some(item), "type").and_then(Value::as_str);
        if item_type == Some("collabAgentToolCall")
            && field(Some(item), "tool").and_then(Value::as_str) == Some("spawnAgent")
        {
            if let (Some(m), Some(Value::Array(receivers))) = (
                started(field(Some(item), "model")),
                field(Some(item), "receiverThreadIds"),
            ) {
                for t in receivers.iter().filter_map(Value::as_str) {
                    models.insert(t.into(), m.clone());
                }
            }
            continue;
        }
        if item_type == Some("subAgentActivity") {
            if let (Some(thread), Some(m)) = (
                field(Some(item), "agentThreadId").and_then(Value::as_str),
                started(field(Some(item), "model")),
            ) {
                models.insert(thread.into(), m);
            }
            continue;
        }
        if method != Some("thread/tokenUsage/updated") {
            continue;
        }
        let Some(thread) = field(Some(p), "threadId").and_then(Value::as_str) else {
            continue;
        };
        let usage = field(Some(p), "tokenUsage");
        let tot = Counts::from_codex(field(usage, "total"));
        let last = Counts::from_codex(field(usage, "last"));
        if !out.snapshot.contains_key(thread)
            && let Some(before) = earlier(thread).and_then(|b| b.totals.get(thread).copied())
        {
            out.snapshot.insert(thread.into(), before);
        }
        let added = match out.snapshot.get(thread) {
            Some(before) if tot.covers(before) => tot.minus(before),
            Some(_) => last,
            None if tot.total() == last.total() => tot,
            None => last,
        };
        used.push((thread.into(), added));
        out.snapshot.insert(thread.into(), tot);
    }
    for (thread, added) in &used {
        let m = models.get(thread).unwrap_or(&model).clone();
        at(&mut out.models, &m).add(added);
    }
    out.models.retain(|_, c| c.total() > 0.0);
    out
}

/// What an ACP agent's run used: its Codex-shaped lines, counted as Codex's, but each run on its own (the adapter's
/// totals start at zero every run).
pub fn count_acp<'s>(lines: impl IntoIterator<Item = &'s str>, run_model: &str) -> Counted {
    Counted {
        runtime: "acp".into(),
        ..count_codex(lines, run_model, &|_| None)
    }
}

/// The thread a Codex run's output says it started (`thread/started`), if it does.
pub fn started_thread<'s>(lines: impl IntoIterator<Item = &'s str>) -> Option<String> {
    for l in lines {
        if !l.contains("thread/started") {
            continue;
        }
        let v = parse(l);
        if let Some(id) =
            field(field(field(v.as_ref(), "params"), "thread"), "id").and_then(Value::as_str)
        {
            return Some(id.into());
        }
    }
    None
}

/// The model of a Codex rollout file's `turn_context`, if it has one.
pub fn rollout_model<'s>(lines: impl IntoIterator<Item = &'s str>) -> Option<String> {
    for l in lines {
        if !l.contains("\"turn_context\"") {
            continue;
        }
        let v = parse(l);
        if let Some(m) = field(field(v.as_ref(), "payload"), "model").and_then(Value::as_str) {
            return Some(m.into());
        }
    }
    None
}
