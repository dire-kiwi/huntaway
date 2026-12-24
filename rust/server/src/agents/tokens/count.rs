//! What a run used, counted from its output. A CLI tells a conversation's sum so far, so what a run before this one
//! had counted is taken off.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::counts::{ByModel, Counts, int};
use crate::contract::types::Agent;
use crate::platform::json;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counted {
    pub agent: Agent,
    pub models: ByModel,
    pub session: Option<String>,
    /// The conversation's sums at the end, for the next run of it.
    pub snapshot: ByModel,
    /// What of them was counted from requests that no result told of.
    pub tail: ByModel,
    pub estimated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Before {
    pub totals: ByModel,
    pub tail: ByModel,
}

/// Each request of the model's, with its model and tokens.
type Requests = BTreeMap<String, (String, Counts)>;

fn add_request(requests: &mut Requests, line: &Value) {
    let m = &line["message"];
    let (Some(model), Some(id)) = (m["model"].as_str().filter(|m| !m.starts_with('<')), m["id"].as_str()) else { return };
    let (u, creation) = (&m["usage"], &m["usage"]["cache_creation"]);
    let counts = Counts {
        input: int(&u["input_tokens"]),
        output: int(&u["output_tokens"]),
        cache_read: int(&u["cache_read_input_tokens"]),
        cache_write: int(&u["cache_creation_input_tokens"]),
        cache_write_1h: int(&creation["ephemeral_1h_input_tokens"]),
        cache_write_5m: int(&creation["ephemeral_5m_input_tokens"]),
        ..Counts::default()
    };
    match requests.get_mut(id) {
        Some((_, have)) => have.output = have.output.max(counts.output),
        None => drop(requests.insert(id.to_owned(), (model.to_owned(), counts))),
    }
}
fn made(requests: &mut Requests) -> Requests {
    let mut made = std::mem::take(requests);
    made.retain(|_, (_, c)| c.total() > 0);
    made
}

pub struct Claude<'a> {
    earlier: &'a dyn Fn(&str) -> Option<Before>,
    out: Counted,
    session: Option<String>,
    /// The conversation whose sums before this run are known.
    base: Option<Option<String>>,
    without_tail: Option<ByModel>,
    since: Requests,
}
impl<'a> Claude<'a> {
    pub fn new(earlier: &'a dyn Fn(&str) -> Option<Before>) -> Self {
        Self { earlier, out: Counted::default(), session: None, base: None, without_tail: None, since: Requests::new() }
    }

    pub fn line(&mut self, text: &str) {
        let has = |what: &str| text.contains(what);
        if !(has("\"assistant\"") || has("\"result\"") || has("\"init\"")) {
            return;
        }
        let Ok(line) = json::from_str::<Value>(text) else { return };
        match line["type"].as_str() {
            Some("assistant") => add_request(&mut self.since, &line),
            Some("system") if line["subtype"] == "init" => {
                if let Some(id) = line["session_id"].as_str() {
                    self.session = Some(id.to_owned());
                }
            }
            Some("result") => self.result(&line),
            _ => {}
        }
    }

    fn result(&mut self, line: &Value) {
        let Some(usage) = line["modelUsage"].as_object().filter(|u| !u.is_empty()) else { return };
        let made = made(&mut self.since);
        let session = line["session_id"].as_str().map(str::to_owned).or_else(|| self.session.clone());
        if self.base.as_ref() != Some(&session) {
            let before = session.as_deref().and_then(self.earlier).unwrap_or_default();
            self.without_tail = (!before.tail.is_empty()).then(|| {
                let mut without = before.totals.clone();
                for (m, tail) in &before.tail {
                    if let Some(c) = without.get_mut(m) {
                        *c = c.minus(tail);
                    }
                }
                without.retain(|_, c| c.total() > 0);
                without
            });
            self.out.snapshot = before.totals;
            self.base = Some(session.clone());
        }
        let totals: ByModel = usage.iter().map(|(m, u)| (m.clone(), Counts::claude(u))).collect();
        let covered = |before: &ByModel| before.iter().all(|(m, b)| totals.get(m).is_some_and(|t| t.covers(b)));
        let has_tail = covered(&self.out.snapshot);
        match self.without_tail.take().filter(covered) {
            Some(without) if !has_tail || self.tail_was_lost(&totals, &without, &made) => self.out.snapshot = without,
            _ if !has_tail => self.out.snapshot = ByModel::new(),
            _ => {}
        }
        for (model, n) in &totals {
            let before = self.out.snapshot.get(model).copied().unwrap_or_default();
            self.out.models.entry(model.clone()).or_default().add(&n.minus(&before));
        }
        self.out.snapshot = totals;
        self.out.session = session;
    }

    /// Whether the requests that a run before counted by itself aren't in the CLI's sums: the ones it made since tell.
    fn tail_was_lost(&mut self, totals: &ByModel, without: &ByModel, made: &Requests) -> bool {
        let with = &self.out.snapshot;
        let changed: Vec<&String> = with.iter().filter(|(m, t)| !without.get(*m).is_some_and(|w| w.same(t))).map(|(m, _)| m).collect();
        let of = |all: &ByModel, m: &str| all.get(m).copied().unwrap_or_default();
        let since = |from: &ByModel| changed.iter().map(|m| of(totals, m).minus(&of(from, m)).fed()).sum::<i64>();
        let (from_with, from_without) = (since(with), since(without));
        let fed: i64 = made.values().filter(|(m, _)| changed.contains(&m)).map(|(_, c)| c.fed()).sum();
        if fed != from_with && fed != from_without {
            self.out.estimated = true;
        }
        (from_without - fed).abs() < (from_with - fed).abs()
    }

    pub fn done(mut self) -> Counted {
        let left = made(&mut self.since);
        if !left.is_empty() && self.base.is_none() {
            if let Some(before) = self.session.as_deref().and_then(self.earlier) {
                (self.out.snapshot, self.out.tail) = (before.totals, before.tail);
            }
            self.out.session = self.session;
        }
        for (model, c) in left.values() {
            self.out.estimated = true;
            for all in [&mut self.out.models, &mut self.out.snapshot, &mut self.out.tail] {
                all.entry(model.clone()).or_default().add(c);
            }
        }
        self.out.models.retain(|_, c| c.is_any());
        self.out
    }
}

fn some_text(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
/// Whether a line of Codex's, or of an ACP agent's, says what was used, or by which model.
pub fn codex_counts(line: &str) -> bool {
    ["collabAgentToolCall", "subAgentActivity", "thread/tokenUsage/updated", "huntaway/model"].iter().any(|w| line.contains(w))
}
pub fn codex(lines: impl Iterator<Item = String>, run_model: &str, earlier: &dyn Fn(&str) -> Option<Before>) -> Counted {
    let mut out = Counted { agent: Agent::Codex, ..Counted::default() };
    let mut model = run_model.to_owned();
    let mut models: HashMap<String, String> = HashMap::new();
    let mut used: Vec<(String, Counts)> = vec![];
    for line in lines.filter(|l| codex_counts(l)) {
        let Ok(v) = json::from_str::<Value>(&line) else { continue };
        let (p, item) = (&v["params"], &v["params"]["item"]);
        if v["method"] == "huntaway/model" {
            model = some_text(&p["model"]).unwrap_or(model);
        } else if item["type"] == "collabAgentToolCall" && item["tool"] == "spawnAgent" {
            let started = item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str);
            if let Some(m) = some_text(&item["model"]) {
                models.extend(started.map(|t| (t.to_owned(), m.clone())));
            }
        } else if item["type"] == "subAgentActivity" {
            if let (Some(m), Some(thread)) = (some_text(&item["model"]), item["agentThreadId"].as_str()) {
                models.insert(thread.to_owned(), m);
            }
        } else if let ("thread/tokenUsage/updated", Some(thread)) = (v["method"].as_str().unwrap_or_default(), p["threadId"].as_str()) {
            let (total, last) = (Counts::codex(&p["tokenUsage"]["total"]), Counts::codex(&p["tokenUsage"]["last"]));
            let before = out.snapshot.get(thread).copied().or_else(|| earlier(thread)?.totals.get(thread).copied());
            let added = match before {
                Some(before) if total.covers(&before) => total.minus(&before),
                None if total.total() == last.total() => total,
                _ => last,
            };
            used.push((thread.to_owned(), added));
            out.snapshot.insert(thread.to_owned(), total);
        }
    }
    for (thread, added) in used {
        out.models.entry(models.get(&thread).unwrap_or(&model).clone()).or_default().add(&added);
    }
    out.models.retain(|_, c| c.total() > 0);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn result(session: &str, input: i64, output: i64) -> String {
        json!({"type": "result", "session_id": session, "modelUsage": {"opus": {"inputTokens": input, "outputTokens": output, "costUSD": 0.5}}}).to_string()
    }
    fn asked(id: &str, input: i64, output: i64) -> String {
        json!({"type": "assistant", "message": {"id": id, "model": "opus", "usage": {"input_tokens": input, "output_tokens": output}}}).to_string()
    }
    fn count(lines: &[String], before: Option<Before>) -> Counted {
        let earlier = move |_: &str| before.clone();
        let mut c = Claude::new(&earlier);
        lines.iter().for_each(|l| c.line(l));
        c.done()
    }
    fn of(input: i64, output: i64) -> ByModel {
        ByModel::from([("opus".to_owned(), Counts { input, output, ..Counts::default() })])
    }

    #[test]
    fn a_conversations_sums_are_counted_once() {
        let c = count(&[asked("m1", 10, 5), result("s", 10, 5), asked("m2", 20, 5), result("s", 30, 10)], None);
        assert_eq!((c.models["opus"].input, c.models["opus"].output, c.estimated), (30, 10, false));
        let next = count(&[result("s", 50, 20)], Some(Before { totals: c.snapshot, tail: ByModel::new() }));
        assert_eq!((next.models["opus"].input, next.models["opus"].output), (20, 10));
        let fresh = count(&[result("s", 5, 1)], Some(Before { totals: of(100, 100), tail: ByModel::new() }));
        assert_eq!(fresh.models["opus"].input, 5);
    }

    #[test]
    fn requests_without_a_result_are_estimated_and_not_counted_again() {
        let cut = count(&[json!({"type": "system", "subtype": "init", "session_id": "s"}).to_string(), asked("m1", 10, 3), asked("m1", 10, 5)], None);
        assert!(cut.estimated && cut.models["opus"].same(&of(10, 5)["opus"]) && cut.tail.len() == 1);
        let before = Before { totals: cut.snapshot, tail: cut.tail };
        // The CLI's own sums have those requests, or lost them.
        let kept = count(&[asked("m2", 20, 5), result("s", 30, 10)], Some(before.clone()));
        assert_eq!((kept.models["opus"].input, kept.estimated), (20, false));
        let lost = count(&[asked("m2", 20, 5), result("s", 20, 5)], Some(before));
        assert_eq!((lost.models["opus"].input, lost.estimated), (20, false));
    }

    #[test]
    fn codexs_threads_are_each_counted() {
        let usage = |thread: &str, total: i64, last: i64| {
            let of = |n: i64| json!({"inputTokens": n, "outputTokens": 1});
            json!({"method": "thread/tokenUsage/updated", "params": {"threadId": thread, "tokenUsage": {"total": of(total), "last": of(last)}}}).to_string()
        };
        let spawned = json!({"method": "item/completed", "params": {"item": {"type": "subAgentActivity", "agentThreadId": "b", "model": "mini"}}});
        let lines = [usage("a", 10, 10), spawned.to_string(), usage("b", 7, 7), usage("a", 25, 15)];
        let c = codex(lines.into_iter(), "gpt", &|_| None);
        assert_eq!((c.models["gpt"].input, c.models["mini"].input), (25, 7));
        let next = codex([usage("a", 30, 5)].into_iter(), "gpt", &|_| Some(Before { totals: c.snapshot.clone(), tail: ByModel::new() }));
        assert_eq!(next.models["gpt"].input, 5);
    }
}
