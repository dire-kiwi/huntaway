//! What a rewind does to the agent's conversation (apps/server/src/git/checkpoints/conversation.ts). Pure.

use huntaway_store::rows::checkpoint::{CheckpointKind, CheckpointRow};
use huntaway_store::rows::json::{Agent, Rewind};
use huntaway_store::rows::task::TaskRow;

/// `Nothing` (there's no conversation yet), `Fresh` (the message started it: the next one starts a new one), or `Back`
/// (the next run takes it back).
#[derive(Debug, Clone, PartialEq)]
pub enum Convo {
    Nothing,
    Fresh,
    Back(Rewind),
}

/// How the agent's conversation goes back to before turn `turn` of `rows` (the task's checkpoints), or why it can't.
/// `session` is the task's session now; `agent` the agent it runs on; `first_user` the thread's first user message (its
/// write number). An ACP agent can't take its conversation back (ACP has no rewind, HE-69): only start a new one.
pub fn conversation(
    session: Option<&str>,
    rows: &[CheckpointRow],
    turn: &CheckpointRow,
    agent: Agent,
    first_user: Option<i64>,
) -> Result<Convo, String> {
    let Some(session) = session else {
        return Ok(Convo::Nothing);
    };
    let (Some(n), Some(message)) = (turn.turn, turn.write_no) else {
        return Err("the message this turn started with isn't known".into());
    };
    let back = |resume_at: Option<&str>, before_turn: Option<&str>| {
        Ok(Convo::Back(Rewind {
            turn: n,
            message_id: message,
            session: session.to_owned(),
            resume_at: resume_at.map(str::to_owned),
            before_turn: before_turn.map(str::to_owned),
            extra: Default::default(),
        }))
    };
    let changed = "the agent's conversation has changed since this message (a new session)";
    // The message started it: the next one starts a new one (with the task's description, as the first does).
    if first_user == Some(message) {
        return Ok(Convo::Fresh);
    }
    match agent {
        Agent::Acp => Err("an ACP agent can't take its conversation back to before a turn".into()),
        Agent::Codex => {
            // Codex reverts the thread to before the turn itself.
            match (&turn.session, &turn.agent_at) {
                (Some(s), Some(at)) if s == session => back(None, Some(at)),
                (Some(s), _) if s != session => Err(changed.into()),
                _ => Err("Codex didn't say which of its turns this was".into()),
            }
        }
        Agent::Claude => {
            // Claude resumes its session at the last message of the turn before, skipping turns already taken out
            // of it.
            for r in rows.iter().rev() {
                if r.kind != CheckpointKind::Turn || r.n >= turn.n || r.stale >= 2 {
                    continue;
                }
                if r.session.as_deref() != Some(session) {
                    return Err(changed.into());
                }
                if let Some(at) = &r.agent_at {
                    return back(Some(at), None);
                }
            }
            Err("the conversation from before this message wasn't recorded (it's from before checkpoints were taken)".into())
        }
    }
}

/// The conversation rollback a run of `task` on its session makes, if there's one for it (`pendingRewind`).
pub fn pending_rewind(task: &TaskRow) -> Option<&Rewind> {
    match (&task.rewind, &task.session_id) {
        (Some(r), Some(s)) if *s == r.session => Some(r),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(n: i64, turn: Option<i64>, session: &str, at: Option<&str>, stale: i64) -> CheckpointRow {
        let mut c = CheckpointRow::new(
            n,
            if turn.is_some() {
                CheckpointKind::Turn
            } else {
                CheckpointKind::Start
            },
            "",
            "",
            None,
            "2026-11-12T00:00:00.000Z",
        );
        c.before_n = Some(n - 1);
        c.turn = turn;
        c.write_no = turn.map(|t| t * 10);
        c.session = Some(session.into());
        c.agent_at = at.map(str::to_owned);
        c.stale = stale;
        c
    }

    fn rewind(
        turn: i64,
        resume_at: Option<&str>,
        before_turn: Option<&str>,
    ) -> Result<Convo, String> {
        Ok(Convo::Back(Rewind {
            turn,
            message_id: turn * 10,
            session: "s".into(),
            resume_at: resume_at.map(str::to_owned),
            before_turn: before_turn.map(str::to_owned),
            extra: Default::default(),
        }))
    }

    #[test]
    fn goes_back_to_the_turn_before_still_in_it() {
        let rows = vec![
            cp(0, None, "s", None, 0),
            cp(1, Some(1), "s", Some("u1"), 0),
            cp(2, Some(2), "s", Some("u2"), 2),
            cp(3, Some(3), "s", Some("u3"), 1),
            cp(4, Some(4), "s", Some("u4"), 0),
        ];
        let back = |t: &CheckpointRow, agent| conversation(Some("s"), &rows, t, agent, Some(10));
        // Turn 2 was taken out of the conversation already; turn 3 only had its files rewound.
        assert_eq!(back(&rows[4], Agent::Claude), rewind(4, Some("u3"), None));
        assert_eq!(back(&rows[3], Agent::Claude), rewind(3, Some("u1"), None));
        assert_eq!(back(&rows[1], Agent::Claude), Ok(Convo::Fresh));
        assert_eq!(back(&rows[4], Agent::Codex), rewind(4, None, Some("u4")));
        assert_eq!(back(&rows[1], Agent::Codex), Ok(Convo::Fresh));
        // A new session since, or no record of where the conversation was.
        assert!(conversation(Some("other"), &rows, &rows[4], Agent::Claude, Some(10)).is_err());
        assert!(conversation(Some("other"), &rows, &rows[4], Agent::Codex, Some(10)).is_err());
        assert!(conversation(Some("s"), &rows, &rows[1], Agent::Claude, Some(5)).is_err());
        assert_eq!(
            conversation(None, &rows, &rows[4], Agent::Claude, Some(10)),
            Ok(Convo::Nothing)
        );
        // HE-69: an ACP agent can't take its conversation back, only start a new one (its files still rewind).
        assert_eq!(
            conversation(Some("s"), &rows, &rows[4], Agent::Acp, Some(10)),
            Err("an ACP agent can't take its conversation back to before a turn".into())
        );
        assert_eq!(
            conversation(Some("s"), &rows, &rows[1], Agent::Acp, Some(10)),
            Ok(Convo::Fresh)
        );
        assert_eq!(
            conversation(None, &rows, &rows[4], Agent::Acp, Some(10)),
            Ok(Convo::Nothing)
        );
    }
}
