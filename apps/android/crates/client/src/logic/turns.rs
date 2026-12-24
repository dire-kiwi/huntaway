//! What each turn of a task changed, and going back to before one (apps/web/src/components/task/turns.ts, Rewind.tsx).

use serde::Deserialize;

use super::badges::plural;
use crate::model::Task;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TurnStats {
    pub files: usize,
    pub additions: u64,
    pub deletions: u64,
    pub excluded_count: usize,
}

/// Whether the agent's conversation can go back too, and why not.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub ok: bool,
    pub fresh: bool,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CanRewind {
    pub ok: bool,
    pub reason: String,
    pub conversation: Conversation,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub turn: i64,
    pub n: i64,
    pub before_n: Option<i64>,
    pub run_id: Option<String>,
    pub message_id: Option<i64>,
    pub text: String,
    /// The board sent the message, not a person.
    pub auto: bool,
    pub review_round: Option<i64>,
    pub status: Option<String>,
    /// It was rewound.
    pub stale: bool,
    pub at: String,
    pub head: Option<String>,
    pub before_head: Option<String>,
    pub stats: Option<TurnStats>,
    /// There are checkpoints to compare.
    pub diff: bool,
    pub rewind: CanRewind,
}

/// The answer of `checkpoints.turns`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Turns {
    pub available: bool,
    pub reason: String,
    pub turns: Vec<Turn>,
    pub head: Option<String>,
}

/// Only a task with a worktree of its own keeps checkpoints.
pub fn has_turns(t: &Task) -> bool {
    t.kind == "task" && t.use_worktree
}

/// The messages to go back to, the last first, each once.
pub fn rewind_choices(turns: &[Turn]) -> Vec<&Turn> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<&Turn> = turns.iter().filter(|t| t.message_id.is_some_and(|id| seen.insert(id)) && !t.stale).collect();
    all.reverse();
    all
}

pub fn stats_said(s: &TurnStats) -> String {
    if s.files == 0 { "no changes".into() } else { format!("{} +{} −{}", plural(s.files, "file"), s.additions, s.deletions) }
}

pub fn turn_said(t: &Turn) -> String {
    match &t.stats {
        Some(stats) => stats_said(stats),
        None if t.before_n.is_none() => "no checkpoint before it".into(),
        None => String::new(),
    }
}

/// One round of fixes after a review: its first turn, its last, and how many.
#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    pub round: i64,
    pub first: Turn,
    pub last: Turn,
    pub turns: usize,
}

/// The rounds of fixes, the last first.
pub fn fix_rounds(turns: &[Turn]) -> Vec<Round> {
    let mut all: Vec<Round> = Vec::new();
    for t in turns {
        if let Some(round) = t.review_round.filter(|n| *n != 0) {
            all.push(Round { round, first: t.clone(), last: t.clone(), turns: 1 });
        } else if let Some(last) = all.last_mut().filter(|r| t.run_id.is_some() && t.run_id == r.first.run_id) {
            last.last = t.clone();
            last.turns += 1;
        }
    }
    all.reverse();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(n: i64, run: &str, message: Option<i64>, round: Option<i64>) -> Turn {
        Turn { n, turn: n, run_id: Some(run.into()), message_id: message, review_round: round, ..Turn::default() }
    }

    #[test]
    fn rounds_hold_the_turns_of_their_run() {
        let all = [
            turn(1, "a", Some(1), None),
            turn(2, "b", Some(2), Some(1)),
            turn(3, "b", None, None),
            turn(4, "c", Some(3), None),
            turn(5, "d", Some(4), Some(2)),
        ];
        let rounds = fix_rounds(&all);
        assert_eq!(rounds.iter().map(|r| (r.round, r.first.n, r.last.n, r.turns)).collect::<Vec<_>>(), [(2, 5, 5, 1), (1, 2, 3, 2)]);
    }

    #[test]
    fn a_message_is_gone_back_to_once_and_not_when_rewound() {
        let gone = Turn { stale: true, ..turn(3, "a", Some(3), None) };
        let all = [turn(1, "a", Some(1), None), turn(2, "a", Some(1), None), gone, turn(4, "a", None, None), turn(5, "b", Some(5), None)];
        assert_eq!(rewind_choices(&all).iter().map(|t| t.n).collect::<Vec<_>>(), [5, 1]);
    }
}
