//! Finished turns told in one line (apps/web/src/components/task/thread/turnFold.ts).

use std::collections::HashSet;
use std::sync::Arc;

use super::badges::plural;
use super::kanban::duration;
use super::thread::is_open;
use super::timeline::{Line, number, request_status};
use crate::model::Item;

/// A turn's steps, told by one line at the first of them.
#[derive(Clone, Debug, Default)]
pub struct Turn {
    /// The first step's key, and the line's own.
    pub at: String,
    pub key: String,
    /// The lines it stands for.
    pub folded: HashSet<String>,
    pub steps: usize,
    /// How it ended; nothing for a subject's turn that goes on.
    pub end: Option<Arc<Item>>,
    /// A step waited for approval, or failed or was refused.
    pub waited: bool,
    pub failed: bool,
}

/// More than this isn't work but a session that was left.
const MOST: f64 = 12.0 * 3_600_000.0;

impl Turn {
    /// How it ended, when not well.
    fn ended(&self) -> Option<String> {
        let end = self.end.as_ref()?;
        let how = super::thread::meta(end, "subtype").filter(|s| *s != "success");
        match () {
            () if end.interrupted => Some("Interrupted".into()),
            () if !end.ok || how.is_some() => Some(format!("Ended: {}", how.unwrap_or("error"))),
            () => None,
        }
    }

    /// What its line says, and what of it is an error.
    pub fn said(&self, running: bool) -> (String, Option<String>) {
        let ms = self.end.as_ref().and_then(|e| e.duration_ms).filter(|ms| (1000.0..MOST).contains(ms));
        let worked = match (&self.end, ms) {
            (None, _) if running => "Working".to_owned(),
            (_, Some(ms)) => format!("Worked for {}", duration(ms as i64)),
            _ => "Worked".to_owned(),
        };
        let cost = self.end.as_ref().and_then(|e| number(e, "total_cost_usd")).map(|usd| format!("${usd:.3}"));
        let bits: Vec<String> = [Some(worked), Some(plural(self.steps, "step")), cost].into_iter().flatten().collect();
        (bits.join(" · "), self.ended())
    }

    pub fn interrupted(&self) -> bool {
        self.end.as_ref().is_some_and(|e| e.interrupted)
    }
}

/// The turns that are over. A learning subject's thinking folds too, and so does its last turn.
pub fn finished_turns(lines: &[Line], learning: bool) -> Vec<Turn> {
    let mut out = Vec::new();
    let mut now = Turn::default();
    let begin = |now: &mut Turn, key: &str| {
        if now.at.is_empty() {
            key.clone_into(&mut now.at);
            now.key = format!("turn:{key}");
        }
        now.folded.insert(key.to_owned());
    };
    for line in lines {
        match line {
            Line::User(it) if !it.steered => now = Turn::default(),
            Line::Tools(calls) => {
                begin(&mut now, line.key());
                now.steps += calls.len();
                now.failed |= calls.iter().any(|c| c.result.is_some() && c.status != "completed");
            }
            Line::Thinking(_) if learning => begin(&mut now, line.key()),
            Line::Request(r) if r.kind_of == "permission" && r.metadata.get("kind").is_none() => {
                now.waited = true;
                now.failed |= request_status(r) == "denied";
                if !is_open(r) {
                    now.folded.insert(line.key().to_owned());
                }
            }
            Line::TurnEnd(it) => {
                let mut turn = std::mem::take(&mut now);
                if !turn.at.is_empty() {
                    turn.folded.insert(line.key().to_owned());
                    turn.end = Some(it.clone());
                    out.push(turn);
                }
            }
            Line::Compact(_, Some(_)) => now = Turn::default(),
            _ => {}
        }
    }
    if learning && !now.at.is_empty() {
        out.push(now);
    }
    out
}

/// `lines` with a line for each finished turn, in place of its steps but for those of the turns that are `opened`.
pub fn fold(lines: Vec<Line>, learning: bool, opened: &HashSet<String>) -> Vec<Line> {
    let turns: Vec<Arc<Turn>> = finished_turns(&lines, learning).into_iter().map(Arc::new).collect();
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(turn) = turns.iter().find(|t| t.at == line.key()) {
            out.push(Line::Turn(turn.clone()));
        }
        if !turns.iter().any(|t| !opened.contains(&t.at) && t.folded.contains(line.key())) {
            out.push(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::timeline::timeline;
    use super::*;

    fn lines() -> Vec<Line> {
        let item = |id: &str, kind: &str, more: Value| {
            let mut v = json!({ "id": id, "type": kind });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            Arc::new(serde_json::from_value::<Item>(v).unwrap())
        };
        let items = [
            item("u", "user_message", json!({ "text": "go" })),
            item("t1", "tool_call", json!({ "name": "Read", "status": "completed", "result": { "content": "" } })),
            item("m", "assistant_message", json!({ "text": "Reading" })),
            item("t2", "tool_call", json!({ "name": "Bash", "status": "failed", "result": { "content": "no" } })),
            item("e", "turn_result", json!({ "ok": true, "duration_ms": 130_000, "metadata": { "num_turns": 2, "total_cost_usd": 0.5 } })),
            item("u2", "user_message", json!({ "text": "more" })),
            item("t3", "tool_call", json!({ "name": "Read", "status": "completed" })),
        ];
        timeline(&items, &[])
    }

    fn keys(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.key().to_owned()).collect()
    }

    #[test]
    fn a_finished_turn_folds_into_a_line() {
        let folded = fold(lines(), false, &HashSet::new());
        assert_eq!(keys(&folded), ["u", "turn:t1", "m", "u2", "t3"], "what was said stays, and the turn that goes on");
        let Line::Turn(turn) = &folded[1] else { panic!("a turn") };
        assert_eq!(turn.said(false), ("Worked for 2m 10s · 2 steps · $0.500".into(), None));
        assert!(turn.failed && !turn.waited);
        assert_eq!(keys(&fold(lines(), false, &["t1".to_owned()].into())), ["u", "turn:t1", "t1", "m", "t2", "e", "u2", "t3"]);
        assert_eq!(keys(&fold(lines(), true, &HashSet::new())), ["u", "turn:t1", "m", "u2", "turn:t3"], "a subject's folds as it goes");
    }
}
